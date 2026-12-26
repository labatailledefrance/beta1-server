//! Bombes, obus, roquettes et missiles du catalogue (G-05) : leur vol, leur **charge** (ce que fait
//! leur explosion : souffle, et s'il y a lieu éclats, part incendiaire, éclair nucléaire), l'arme
//! nucléaire (têtes, tir balistique).

use schemars::JsonSchema;
use serde::Deserialize;

use beta1_common::catalogue::{
    ArmeNucleaire as ArmeNucleaireCompilee, Balistique as BalistiqueCompilee, Charge as ChargeCompilee,
    Eclats as EclatsCompiles, Fusee as FuseeCompilee, IdRessource, TypeBombe,
};

use super::{LargageEau, SonsBombe, borne};

/// Bombe guidée, obus, roquette ou missile (G-05). Valeurs publiques approchées, à vérifier ;
/// rayons et bruit : hypothèses, à régler en tests de jeu (D-06).
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Bombe {
    /// Munition (identifiant d'un objet `ressource`).
    pub munition: String,
    /// Distance au point visé sous laquelle l'aéronef la largue (km) ; sans objet pour un
    /// missile balistique.
    #[serde(default)]
    #[schemars(range(min = 0.1, max = 1000.0))]
    pub portee_largage: Option<f64>,
    /// Vitesse moyenne de son vol, du largage à l'impact (m/s) ; sans objet pour un missile
    /// balistique.
    #[serde(default)]
    #[schemars(range(min = 10.0, max = 3000.0))]
    pub vitesse: Option<f64>,
    /// Écart de l'impact au point visé, au plus (m), quand un JTAC guide la frappe.
    #[schemars(range(min = 0.0, max = 500.0))]
    pub precision: f64,
    /// Écart de l'impact au point visé, au plus (m), sans JTAC à portée du point visé : au
    /// moins la précision ; la précision par défaut.
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 1000.0))]
    pub ecart_sans_guidage: Option<f64>,
    /// Elle vise des coordonnées (GPS, inertie) : un aéronef la largue même si les nuages lui cachent le sol (A-11) ; non
    /// par défaut : il attend qu'ils se lèvent.
    #[serde(default)]
    pub tous_temps: bool,
    /// Sa charge : ce que fait son explosion (une par tête) ; sans elle, de l'eau ou une fusée.
    #[serde(default)]
    pub charge: Option<Charge>,
    /// Arme nucléaire (G-05, H-04) : têtes, tir balistique ; sa charge est nucléaire.
    #[serde(default)]
    pub nucleaire: Option<ArmeNucleaire>,
    /// Eau ou retardant (A-06), au lieu d'une charge : elle mouille son point d'impact.
    #[serde(default)]
    pub eau: Option<LargageEau>,
    /// Fusée éclairante (A-11), au lieu d'une charge : elle s'ouvre en l'air, et brûle en descendant.
    #[serde(default)]
    pub fusee: Option<Fusee>,
    /// Ses sons. De l'affichage, hors du hash d'état.
    #[serde(default)]
    pub sons: SonsBombe,
}

/// Fusée d'un obus éclairant (`[bombe.fusee]`) : la nuit, tireurs et zombies voient comme de jour ce qu'elle éclaire.
#[derive(Deserialize, JsonSchema, Debug, Clone, Copy, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Fusee {
    /// Rayon éclairé au sol (m).
    #[schemars(range(min = 1.0, max = 5000.0))]
    pub rayon: f64,
    /// Durée où elle brûle (s) : elle s'éteint au sol.
    #[schemars(range(min = 1.0, max = 600.0))]
    pub duree: f64,
    /// Hauteur où elle s'ouvre (m).
    #[schemars(range(min = 1.0, max = 5000.0))]
    pub hauteur: f64,
    /// Distance d'où sa lumière attire les zombies (m).
    #[schemars(range(min = 0.0, max = 20000.0))]
    pub attirance: f64,
}

impl Fusee {
    fn compiler(&self) -> FuseeCompilee {
        let reel = |v: f64| v as f32;
        FuseeCompilee {
            rayon: reel(self.rayon),
            duree: reel(self.duree),
            hauteur: reel(self.hauteur),
            attirance: reel(self.attirance),
        }
    }

    fn verifier(&self, erreurs: &mut Vec<String>) {
        borne("fusee.rayon", self.rayon, 1.0, 5000.0, erreurs);
        borne("fusee.duree", self.duree, 1.0, 600.0, erreurs);
        borne("fusee.hauteur", self.hauteur, 1.0, 5000.0, erreurs);
        borne("fusee.attirance", self.attirance, 0.0, 20000.0, erreurs);
    }
}

/// Charge d'une arme (G-05) : ce que fait son explosion, une partie par effet.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Charge {
    /// Rendement (kg d'équivalent TNT ; 1 kt = 10⁶ kg).
    #[schemars(range(min = 0.001, max = 1.0e12))]
    pub rendement: f64,
    /// Hauteur de l'explosion au-dessus du sol (m) ; 0 par défaut : au sol.
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 5000.0))]
    pub hauteur: f64,
    /// Portée de son bruit (m) : les zombies qui l'entendent y vont.
    #[schemars(range(min = 0.0, max = 100000.0))]
    pub bruit: f64,
    /// Ses éclats, s'il en a.
    #[serde(default)]
    pub eclats: Option<Eclats>,
    /// Rayon où elle allume la végétation (m), si elle est incendiaire.
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 1000.0))]
    pub incendiaire: Option<f64>,
    /// Rayon du cratère qu'elle laisse (m), si elle explose au sol (B-05) : environ 0,8 × W^⅓
    /// (W : rendement en kg d'équivalent TNT, sol meuble, à vérifier). Gardé s'il couvre une
    /// case de 2 m (au moins 1 m).
    #[serde(default)]
    #[schemars(range(min = 0.0, max = 500.0))]
    pub cratere: Option<f64>,
    /// Nucléaire : la moitié de son rendement dans le souffle, le tiers en chaleur (éclair).
    #[serde(default)]
    pub nucleaire: bool,
}

/// Éclats d'une charge (G-05) : ils blessent les humains à découvert et peuvent toucher la tête
/// des zombies, de moins en moins jusqu'au bord de leur rayon.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Eclats {
    /// Rayon (m).
    #[schemars(range(min = 0.1, max = 2000.0))]
    pub rayon: f64,
    /// Chance de toucher la tête d'un zombie au point d'impact.
    #[schemars(range(min = 0.0, max = 1.0))]
    pub tete: f64,
}

/// Arme nucléaire (G-05, H-04) : ce qui la distingue d'une autre, hors de sa charge. Valeurs
/// publiques, à vérifier (D-06).
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ArmeNucleaire {
    /// Têtes (MIRV), une cible chacune ; 1 par défaut.
    #[serde(default = "une_tete")]
    #[schemars(range(min = 1, max = 16))]
    pub tetes: u8,
    /// Missile balistique tiré d'un SNLE, sur ordre transmis par le CTM ; absent : tiré d'un avion.
    #[serde(default)]
    pub balistique: Option<Balistique>,
}

fn une_tete() -> u8 {
    1
}

/// Missile balistique d'un SNLE : délais, une fois l'ordre donné par le CTM.
#[derive(Deserialize, JsonSchema, Debug, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Balistique {
    /// Transmission de l'ordre par le CTM, une fois le vote acquis (min).
    #[schemars(range(min = 0.0, max = 120.0))]
    pub transmission: f64,
    /// Vol du missile, quelle que soit la cible (min).
    #[schemars(range(min = 0.1, max = 120.0))]
    pub vol: f64,
    /// Écart entre l'arrivée de deux têtes (s).
    #[schemars(range(min = 0.0, max = 600.0))]
    pub ecart_tetes: f64,
}

impl Bombe {
    /// Compilée, sa munition résolue.
    pub fn compiler(&self, id: &str, munition: IdRessource) -> TypeBombe {
        let nucleaire = self.nucleaire.as_ref().map(|n| ArmeNucleaireCompilee {
            tetes: n.tetes,
            balistique: n.balistique.as_ref().map(|x| BalistiqueCompilee {
                transmission: (x.transmission * 60.0) as f32,
                vol: (x.vol * 60.0) as f32,
                ecart_tetes: x.ecart_tetes as f32,
            }),
        });
        TypeBombe {
            id: id.to_owned(),
            munition,
            // Sans objet pour un missile balistique : une valeur quelconque, positive.
            portee_largage: (self.portee_largage.unwrap_or(1.0) * 1000.0) as f32,
            vitesse: self.vitesse.unwrap_or(1000.0) as f32,
            precision: self.precision as f32,
            ecart_sans_guidage: self.ecart_sans_guidage.unwrap_or(self.precision) as f32,
            tous_temps: self.tous_temps,
            charge: Charge::compiler(self.charge.as_ref()),
            nucleaire,
            eau: self.eau.as_ref().map(LargageEau::compiler),
            fusee: self.fusee.as_ref().map(Fusee::compiler),
        }
    }

    pub(super) fn verifier(&self, erreurs: &mut Vec<String>) {
        let balistique = self.nucleaire.as_ref().is_some_and(|n| n.balistique.is_some());
        match (self.portee_largage, self.vitesse) {
            (Some(p), Some(v)) => {
                borne("portee_largage", p, 0.1, 1000.0, erreurs);
                borne("vitesse", v, 10.0, 3000.0, erreurs);
            }
            _ if balistique => {}
            _ => erreurs.push("portee_largage et vitesse : obligatoires, sauf pour un missile balistique".into()),
        }
        match (&self.charge, &self.eau, &self.fusee) {
            (Some(c), None, None) => c.verifier(erreurs),
            (None, Some(e), None) => e.verifier(erreurs),
            (None, None, Some(f)) => f.verifier(erreurs),
            _ => erreurs
                .push("charge, eau ou fusee : l'une des trois ([bombe.charge], [bombe.eau] ou [bombe.fusee])".into()),
        }
        if self.charge.as_ref().is_some_and(|c| c.nucleaire) != self.nucleaire.is_some() {
            erreurs
                .push("charge.nucleaire : une charge nucléaire va avec une arme nucléaire ([bombe.nucleaire])".into());
        }
        if let Some(n) = &self.nucleaire {
            if !(1..=beta1_common::catalogue::MAX_TETES).contains(&usize::from(n.tetes)) {
                erreurs.push(format!("nucleaire.tetes = {} hors des bornes [1, 16]", n.tetes));
            }
            if n.tetes > 1 && n.balistique.is_none() {
                erreurs.push("nucleaire.tetes : plusieurs têtes pour un missile balistique seulement".into());
            }
            if let Some(b) = &n.balistique {
                borne("nucleaire.balistique.transmission", b.transmission, 0.0, 120.0, erreurs);
                borne("nucleaire.balistique.vol", b.vol, 0.1, 120.0, erreurs);
                borne("nucleaire.balistique.ecart_tetes", b.ecart_tetes, 0.0, 600.0, erreurs);
            }
        }
        borne("precision", self.precision, 0.0, 500.0, erreurs);
        if let Some(e) = self.ecart_sans_guidage {
            borne("ecart_sans_guidage", e, 0.0, 1000.0, erreurs);
            if e < self.precision {
                erreurs.push("ecart_sans_guidage inférieur à precision".to_owned());
            }
        }
        if self.munition.trim().is_empty() {
            erreurs.push("munition vide".to_owned());
        }
    }
}

impl Charge {
    /// Compilée ; de l'eau, une fusée n'en ont pas : rien n'explose.
    fn compiler(c: Option<&Charge>) -> ChargeCompilee {
        let reel = |v: f64| v as f32;
        ChargeCompilee {
            rendement: c.map_or(0.0, |c| reel(c.rendement)),
            hauteur: c.map_or(0.0, |c| reel(c.hauteur)),
            bruit: c.map_or(0.0, |c| reel(c.bruit)),
            eclats: c
                .and_then(|c| c.eclats.as_ref())
                .map(|e| EclatsCompiles { rayon: reel(e.rayon), tete: reel(e.tete) }),
            incendiaire: c.and_then(|c| c.incendiaire).map(reel),
            cratere: c.and_then(|c| c.cratere).map(reel),
            nucleaire: c.is_some_and(|c| c.nucleaire),
        }
    }

    fn verifier(&self, erreurs: &mut Vec<String>) {
        borne("charge.rendement", self.rendement, 0.001, 1.0e12, erreurs);
        borne("charge.hauteur", self.hauteur, 0.0, 5000.0, erreurs);
        borne("charge.bruit", self.bruit, 0.0, 100000.0, erreurs);
        if let Some(e) = &self.eclats {
            borne("charge.eclats.rayon", e.rayon, 0.1, 2000.0, erreurs);
            borne("charge.eclats.tete", e.tete, 0.0, 1.0, erreurs);
        }
        if let Some(i) = self.incendiaire {
            borne("charge.incendiaire", i, 0.0, 1000.0, erreurs);
        }
        if let Some(r) = self.cratere {
            borne("charge.cratere", r, 0.0, 500.0, erreurs);
        }
    }
}
