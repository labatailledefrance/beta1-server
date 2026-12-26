//! Largages (D-05) : plateformes de largage lourd et parachutistes sous voile.
//!
//! Un avion qui en est capable (`largage` au catalogue) suit l'axe de l'ordre `Larguer` et y
//! largue sa cargaison en plateformes ([`PlateformeLarguee`], phase Mouvement), une ressource
//! par plateforme, jusqu'à la charge d'une plateforme. Sous voile, elle descend à la verticale
//! à sa vitesse de descente, dérivée par le vent réel au point de largage (A-11), avec un
//! écart propre à chacune : son point et son tick d'arrivée sont fixés au largage, comme
//! l'impact d'une bombe ([`crate::frappes`]). La tile d'arrivée s'active à temps.
//!
//! À l'arrivée (phase Logistique) : sur la terre où l'on marche, hors du bâti, elle devient
//! un dépôt au sol qui porte sa cargaison ([`crate::logistique`]) et une construction bâtie,
//! la plateforme ([`crate::constructions`]), qui ferme le passage de son emprise sans couper
//! la vue (elle est plus basse que l'œil) ; vidée, le dépôt disparaît et la plateforme reste,
//! un décor. En mer, sur l'estran couvert ou sur un bâtiment : perdue.
//!
//! Un **parachutiste** ([`Saute`]) descend de même : l'unité est à bord de son parachute, dont elle porte le numéro
//! ([`Transborde`]), jusqu'au sol, où elle reprend pied à la case praticable la plus proche ; au-dessus d'un toit, elle
//! glisse à côté. En mer, elle est perdue.
//!
//! L'**équipage éjecté** d'un avion perdu ([`Ejecte`]) descend de même, mais n'est pas encore une unité : il le devient au
//! sol ([`EquipageAuSol`]), dans un groupe à lui que lève le commandement ([`crate::commandement`]), à récupérer.

use bevy::prelude::*;

use beta1_common::geo::Pos;
use beta1_common::protocol::{PlateformeVue, SousVoile};
use beta1_common::rng::{hash3, uniform};

use crate::aeronefs::{Debarque, Perdue};
use crate::app::{DT, Phase, ScenarioEnCours, Tick};
use crate::catalogue::{IdConstruction, IdRessource, IdUnite};
use crate::etat::Inscrire;
use crate::meteo::{Horloge, Meteo};
use crate::navires::Transborde;
use crate::quais::MiseATerre;
use crate::tiles::terrain::{P_BATI, P_EAU, P_PIETON, places_a_pied};
use crate::tiles::{ActiverTile, PERIODE_DEMANDE, TileActive, TilesActives};
use crate::unites::ProchaineUnite;

/// Écart au plus d'une plateforme à son point de chute sans vent (m) : voile, largage.
pub const DISPERSION: f32 = 40.0;

/// Une plateforme larguée par un avion (phase Mouvement).
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct PlateformeLarguee {
    /// Numéro de l'avion.
    pub aeronef: u32,
    /// Point de largage, au sol sous l'avion.
    pub de: Pos,
    /// Hauteur de largage (m).
    pub hauteur: f32,
    /// Cap de l'avion (rad) : celui de la plateforme au sol.
    pub cap: f32,
    /// Ressource.
    pub ressource: IdRessource,
    /// Quantité, dans l'unité de compte de la ressource.
    pub quantite: f32,
    /// Plateforme posée au sol.
    pub plateforme: IdConstruction,
    /// Vitesse de descente (m/s).
    pub descente: f32,
    /// Rang de la plateforme dans le largage.
    pub rang: u16,
}

/// Une unité saute en parachute d'un avion (phase Mouvement).
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct Saute {
    /// Numéro de l'unité.
    pub unite: u32,
    /// Point du saut, au sol sous l'avion.
    pub de: Pos,
    /// Hauteur du saut (m).
    pub hauteur: f32,
    /// Cap de l'avion (rad).
    pub cap: f32,
    /// Vitesse de descente (m/s).
    pub descente: f32,
}

/// Un membre de l'équipage d'un avion perdu s'éjecte (phase Mouvement).
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct Ejecte {
    /// Numéro de l'avion.
    pub aeronef: u32,
    /// Son type d'unité.
    pub genre: IdUnite,
    /// Son rang dans l'équipage.
    pub rang: u16,
    /// Point de l'éjection, au sol sous l'avion.
    pub de: Pos,
    /// Hauteur de l'éjection (m).
    pub hauteur: f32,
    /// Cap de l'avion (rad).
    pub cap: f32,
    /// Vitesse de descente (m/s).
    pub descente: f32,
}

/// Un membre d'équipage éjecté a touché terre (phase Combat) ; ceux d'un même avion se suivent.
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct EquipageAuSol {
    /// Numéro de l'avion perdu.
    pub aeronef: u32,
    /// Son type d'unité.
    pub genre: IdUnite,
    /// Où il a pris pied.
    pub pos: Pos,
}

/// Une plateforme arrivée au sol, à poser (phase Logistique) : dépôt et construction.
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct PlateformeAuSol {
    /// Point d'arrivée.
    pub pos: Pos,
    /// Cap de la plateforme, en 1/256 de tour depuis l'est.
    pub cap: u8,
    /// Ressource.
    pub ressource: IdRessource,
    /// Quantité.
    pub quantite: f32,
    /// Construction posée.
    pub plateforme: IdConstruction,
}

/// Ce qui descend sous voile.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Voile {
    /// Une plateforme chargée.
    Fret {
        /// Ressource.
        ressource: IdRessource,
        /// Quantité.
        quantite: f32,
        /// Construction posée à l'arrivée.
        plateforme: IdConstruction,
    },
    /// Cette unité, par son numéro.
    Parachutiste(u32),
    /// Un membre de l'équipage d'un avion perdu, pas encore une unité.
    Ejecte {
        /// Numéro de l'avion.
        aeronef: u32,
        /// Son type d'unité.
        genre: IdUnite,
        /// Son rang dans l'équipage.
        rang: u16,
    },
}

/// Une plateforme ou un parachutiste sous voile.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlateformeEnVol {
    /// Numéro, dans la suite des unités : le client la voit.
    pub numero: u32,
    /// Tick du largage.
    pub largage: u64,
    /// Tick d'arrivée au sol.
    pub arrivee: u64,
    /// Point de largage.
    pub de: Pos,
    /// Point d'arrivée.
    pub pos: Pos,
    /// Hauteur de largage (m).
    pub hauteur: f32,
    /// Cap au sol, en 1/256 de tour.
    pub cap: u8,
    /// Ce qui descend.
    pub charge: Voile,
}

impl PlateformeEnVol {
    /// Position au sol et hauteur (m) au tick `t` : elle glisse du point de largage à son
    /// point d'arrivée en descendant à vitesse constante.
    pub fn position(&self, t: u64) -> (Pos, f32) {
        let duree = self.arrivee.saturating_sub(self.largage).max(1) as f32;
        let s = (t.saturating_sub(self.largage) as f32 / duree).min(1.0);
        let v = self.de.vector_to(self.pos);
        (self.de.offset([v[0] * s, v[1] * s]), self.hauteur * (1.0 - s))
    }

    /// Vue du client au tick `t`.
    pub fn vue(&self, t: u64) -> PlateformeVue {
        let (pos, h) = self.position(t);
        PlateformeVue {
            numero: self.numero,
            pos,
            hauteur: (h * 10.0).round().clamp(0.0, f32::from(u16::MAX)) as u16,
            cap: self.cap,
            charge: match self.charge {
                Voile::Fret { ressource, .. } => SousVoile::Fret(ressource.0),
                Voile::Parachutiste(unite) => SousVoile::Parachutiste(unite),
                Voile::Ejecte { genre, .. } => SousVoile::Ejecte(genre.0),
            },
        }
    }
}

/// Plateformes et parachutistes sous voile, triés par (tick d'arrivée, numéro).
#[derive(Resource, Debug, Clone, Default)]
pub struct PlateformesEnVol(pub Vec<PlateformeEnVol>);

impl PlateformesEnVol {
    /// Avions perdus dont l'équipage descend, et où le premier touchera le sol (alerte, D-04).
    pub fn equipages(&self) -> impl Iterator<Item = (u32, Pos)> + '_ {
        self.0.iter().filter_map(|p| match p.charge {
            Voile::Ejecte { aeronef, rang: 0, .. } => Some((aeronef, p.pos)),
            _ => None,
        })
    }
}

/// Arrivée des plateformes au sol : la logistique et les constructions les posent après.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct Arrivees;

/// Plugin des largages.
pub struct LargagesPlugin;

impl Plugin for LargagesPlugin {
    fn build(&self, app: &mut App) {
        app.inscrire_ressource::<PlateformesEnVol>("largages")
            .inscrire_messages::<EquipageAuSol>("largages.equipages_au_sol");
        app.add_message::<PlateformeLarguee>()
            .add_message::<PlateformeAuSol>()
            .add_message::<Saute>()
            .add_message::<Ejecte>()
            .init_resource::<PlateformesEnVol>()
            .add_systems(
                FixedUpdate,
                (ouvrir, arriver)
                    .chain()
                    .in_set(Phase::Combat)
                    .in_set(Arrivees)
                    .after(crate::frappes::Explosions)
                    .before(crate::incendies::Propagation),
            );
    }
}

/// Un largage à ouvrir : de quoi fixer où et quand il touche le sol.
struct Ouverture {
    de: Pos,
    hauteur: f32,
    descente: f32,
    cap: f32,
    /// De quoi disperser les largages d'un même tick.
    graine: (u64, u64),
    charge: Voile,
}

/// Met sous voile les plateformes larguées, les parachutistes et les équipages éjectés : point et tick d'arrivée fixés au
/// largage.
#[allow(clippy::too_many_arguments)]
fn ouvrir(
    tick: Res<Tick>,
    scenario: Res<ScenarioEnCours>,
    (horloge, meteo): (Res<Horloge>, Res<Meteo>),
    (mut plateformes, mut sauts, mut ejections): (
        MessageReader<PlateformeLarguee>,
        MessageReader<Saute>,
        MessageReader<Ejecte>,
    ),
    mut en_vol: ResMut<PlateformesEnVol>,
    mut prochain: ResMut<ProchaineUnite>,
    mut activer: MessageWriter<ActiverTile>,
    mut transbordes: MessageWriter<Transborde>,
) {
    let fret = plateformes.read().map(|l| Ouverture {
        de: l.de,
        hauteur: l.hauteur,
        descente: l.descente,
        cap: l.cap,
        graine: (u64::from(l.aeronef), u64::from(l.rang)),
        charge: Voile::Fret { ressource: l.ressource, quantite: l.quantite, plateforme: l.plateforme },
    });
    let sauts = sauts.read().map(|s| Ouverture {
        de: s.de,
        hauteur: s.hauteur,
        descente: s.descente,
        cap: s.cap,
        graine: (u64::from(s.unite), u64::MAX),
        charge: Voile::Parachutiste(s.unite),
    });
    let ejections = ejections.read().map(|e| Ouverture {
        de: e.de,
        hauteur: e.hauteur,
        descente: e.descente,
        cap: e.cap,
        graine: (u64::from(e.aeronef), u64::MAX - u64::from(e.rang)),
        charge: Voile::Ejecte { aeronef: e.aeronef, genre: e.genre, rang: e.rang },
    });
    let nouvelles: Vec<Ouverture> = fret.chain(sauts).chain(ejections).collect();
    let graine = scenario.0.as_ref().map_or(0, |s| s.graine);
    let heure = horloge.heure(tick.0);
    for l in &nouvelles {
        let duree = (l.hauteur / l.descente.max(0.1)).max(DT);
        let vent = meteo.au_point(l.de, heure).vent_ms();
        let id = hash3(graine ^ tick.0, l.graine.0, l.graine.1);
        let angle = uniform(id) * std::f32::consts::TAU;
        let ecart = DISPERSION * uniform(hash3(id, 1, 0)).sqrt();
        let pos = l.de.offset([vent[0] * duree + ecart * angle.cos(), vent[1] * duree + ecart * angle.sin()]);
        let ticks = (duree / DT).ceil().max(1.0) as u64;
        activer.write(ActiverTile(pos.normalized().tile));
        let numero = prochain.0;
        prochain.0 += 1;
        info!("{numero} sous voile : {:?}, au sol dans {duree:.0} s", l.charge);
        if let Voile::Parachutiste(unite) = l.charge {
            transbordes.write(Transborde { unite, navire: numero });
        }
        en_vol.0.push(PlateformeEnVol {
            numero,
            largage: tick.0,
            arrivee: tick.0 + ticks,
            de: l.de,
            pos: pos.normalized(),
            hauteur: l.hauteur,
            cap: beta1_common::protocol::cap_octet(l.cap),
            charge: l.charge,
        });
    }
    if !nouvelles.is_empty() {
        en_vol.0.sort_unstable_by_key(|p| (p.arrivee, p.numero));
    }
    // Les tiles où ils descendent restent demandées jusqu'à leur arrivée (A-01).
    if tick.0.is_multiple_of(PERIODE_DEMANDE) {
        let voulues: std::collections::BTreeSet<_> = en_vol.0.iter().map(|p| p.pos.tile).collect();
        activer.write_batch(voulues.into_iter().map(ActiverTile));
    }
}

/// Arrivée au sol : une plateforme est posée sur la terre où l'on marche, perdue en mer ou sur un bâtiment ; une personne
/// prend pied à la case la plus proche où l'on marche, perdue en mer.
fn arriver(
    tick: Res<Tick>,
    actives: Res<TilesActives>,
    tiles: Query<&TileActive>,
    mut en_vol: ResMut<PlateformesEnVol>,
    (mut au_sol, mut equipages): (MessageWriter<PlateformeAuSol>, MessageWriter<EquipageAuSol>),
    (mut debarques, mut a_terre, mut perdues): (
        MessageWriter<Debarque>,
        MessageWriter<MiseATerre>,
        MessageWriter<Perdue>,
    ),
) {
    let n = en_vol.0.iter().take_while(|p| p.arrivee <= tick.0).count();
    if n == 0 {
        return;
    }
    for p in en_vol.0.drain(..n) {
        let terrain = actives.0.get(&p.pos.tile).and_then(|&e| tiles.get(e).ok()).map(|t| &t.terrain);
        let passage = terrain.zip(crate::tiles::terrain::case(p.pos.local));
        let passage = passage.and_then(|(t, k)| t.passage.get(k).copied());
        let praticable = passage.is_some_and(|x| x & P_PIETON != 0 && x & (P_EAU | P_BATI) == 0);
        // Une personne : pas dans l'eau.
        let pied = terrain.filter(|_| passage.is_some_and(|x| x & P_EAU == 0));
        let pied = pied.map(|t| places_a_pied(t, p.pos, 1).first().copied().unwrap_or(p.pos));
        match p.charge {
            Voile::Fret { ressource, quantite, plateforme } if praticable => {
                info!("plateforme {} au sol", p.numero);
                au_sol.write(PlateformeAuSol { pos: p.pos, cap: p.cap, ressource, quantite, plateforme });
            }
            Voile::Fret { .. } => info!("plateforme {} perdue (mer, bâtiment ou tile inactive)", p.numero),
            Voile::Parachutiste(unite) => match pied {
                Some(pos) => {
                    debarques.write(Debarque { unite, pos });
                    a_terre.write(MiseATerre { unite });
                }
                None => {
                    info!("parachutiste {unite} perdu en mer");
                    perdues.write(Perdue { unite });
                }
            },
            Voile::Ejecte { aeronef, genre, .. } => match pied {
                Some(pos) => {
                    equipages.write(EquipageAuSol { aeronef, genre, pos });
                }
                None => info!("équipage de l'avion {aeronef} : un membre perdu en mer"),
            },
        }
    }
}

crate::etat::format::sauver_newtype!(PlateformesEnVol);
crate::etat::format::sauver_struct!(EquipageAuSol { aeronef, genre, pos });
crate::etat::format::sauver_struct!(PlateformeEnVol { numero, largage, arrivee, de, pos, hauteur, cap, charge });

impl crate::etat::format::Sauver for Voile {
    fn ecrire(&self, w: &mut beta1_common::codec::Writer) {
        match self {
            Voile::Fret { ressource, quantite, plateforme } => {
                w.u8(0);
                (*ressource, *quantite, *plateforme).ecrire(w);
            }
            Voile::Parachutiste(unite) => {
                w.u8(1);
                unite.ecrire(w);
            }
            Voile::Ejecte { aeronef, genre, rang } => {
                w.u8(2);
                (*aeronef, *genre, *rang).ecrire(w);
            }
        }
    }
    fn lire(r: &mut beta1_common::codec::Reader) -> beta1_common::codec::Result<Self> {
        use crate::etat::format::Sauver;
        Ok(match r.u8()? {
            0 => {
                let (ressource, quantite, plateforme) = Sauver::lire(r)?;
                Voile::Fret { ressource, quantite, plateforme }
            }
            1 => Voile::Parachutiste(Sauver::lire(r)?),
            2 => {
                let (aeronef, genre, rang) = Sauver::lire(r)?;
                Voile::Ejecte { aeronef, genre, rang }
            }
            _ => return Err(beta1_common::codec::Invalid),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use beta1_common::geo::TileId;

    #[test]
    fn descente_reguliere() {
        let de = Pos { tile: TileId { ix: 140, iy: 6828 }, local: [0.0, 0.0] };
        let p = PlateformeEnVol {
            numero: 9,
            largage: 100,
            arrivee: 1100,
            de,
            pos: de.offset([30.0, -40.0]),
            hauteur: 300.0,
            cap: 0,
            charge: Voile::Fret { ressource: IdRessource(1), quantite: 800.0, plateforme: IdConstruction(0) },
        };
        let (q, h) = p.position(100);
        assert!(q.distance(de) < 0.01 && (h - 300.0).abs() < 0.01);
        let (q, h) = p.position(600);
        assert!((q.distance(de) - 25.0).abs() < 0.01 && (h - 150.0).abs() < 0.01);
        let (q, h) = p.position(5000);
        assert!(q.distance(p.pos) < 0.01 && h == 0.0);
        assert_eq!(p.vue(600).hauteur, 1500);
    }
}
