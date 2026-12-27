//! Barre de vie des navires (G-05) : le souffle d'une explosion les avarie, puis les met hors de combat.
//!
//! **Avarié** (la moitié de sa barre perdue), un navire marche à l'allure que lui laisse son type, et ne prend pas la haute
//! mer : il rallie un port par ses propres moyens. **Hors de combat** (toute sa barre), il ne fait plus route et ne tire
//! plus, et ne se répare pas ; il reste à flot, et se vide : ceux qu'il porte sont à l'abri dans sa coque, et ses stocks
//! aussi. Ses engins de débarquement, au radier, ne sentent rien.
//!
//! À quai d'un port tenu, un navire se répare sans qu'on l'ordonne, comme il y fait ses pleins ([`super::soutes`]) : il
//! prend ses pièces aux dépôts du port à mesure que le travail avance ([`BarreDeVie`]). Sans pièces, il attend.

use bevy::prelude::*;

use beta1_common::catalogue::TypeNavire;
use beta1_common::protocol::Consigne;

use super::{Nage, Navire, OrdreNavire};
use crate::app::{Phase, Tick, secondes};
use crate::catalogue::Catalogue;
use crate::etat::Inscrire;
use crate::explosions::{Eclair, Effets, Explosion, perte_apres};
use crate::logistique::travail::{self, BarreDeVie};
use crate::logistique::{Demande, Demandeur, Livraison, Service};
use crate::navigation::escales::Escales;
use crate::unites::combat::Feu;

/// Période des réparations (ticks) : 1 s.
const PERIODE: u64 = secondes(1);
/// Vitesse de ces réparations : aucun mécanicien ne s'y ajoute.
const ALLURE: f32 = 1.0;

/// État de la coque d'un navire.
#[derive(Component, Debug, Clone, Default, PartialEq)]
pub struct Coque(pub BarreDeVie);

crate::etat::format::sauver_newtype!(Coque);

/// Ajoute la barre de vie au plugin des navires.
pub(super) fn brancher(app: &mut App) {
    app.inscrire_composant::<Navire, Coque>("navires.coque");
    app.add_systems(FixedUpdate, souffler.in_set(Effets).after(crate::unites::Victimes))
        .add_systems(
            FixedUpdate,
            demander.in_set(Phase::Logistique).after(super::fret::charger).before(super::soutes::ravitailler),
        )
        .add_systems(FixedUpdate, reparer.in_set(Phase::Logistique).after(Service));
}

impl Coque {
    /// Il ne va plus qu'à l'allure d'un navire avarié.
    pub fn avariee(&self) -> bool {
        self.0.avarie()
    }

    /// Il ne fait plus route, et ne tire plus.
    pub fn hors_de_combat(&self) -> bool {
        self.0.perdu()
    }

    /// Vitesse (m/s) que son état laisse à un navire de type `t`.
    pub(super) fn vitesse(&self, t: &TypeNavire) -> f32 {
        match (self.hors_de_combat(), self.avariee()) {
            (true, _) => 0.0,
            (false, true) => t.vitesse * t.allure_avarie,
            (false, false) => t.vitesse,
        }
    }

    /// Le navire `numero` peut encore suivre `consigne` : hors de combat, il ne fait plus que se vider.
    pub(super) fn permet(&self, numero: u32, consigne: &Consigne) -> bool {
        let se_vide = match *consigne {
            Consigne::Tenir | Consigne::Debarquer => true,
            Consigne::Transborder { navire, .. } => navire == numero,
            _ => false,
        };
        se_vide || !self.hors_de_combat()
    }
}

/// Le souffle des explosions de ce tick entame les navires à flot : de chacune, le pire de ce que reçoivent leur étrave,
/// leur milieu et leur poupe.
fn souffler(
    catalogue: Res<Catalogue>,
    mut eclairs: MessageReader<Eclair>,
    mut navires: Query<(Entity, &Navire, &mut Nage, &mut OrdreNavire, &mut Coque)>,
    mut commands: Commands,
) {
    let explosions: Vec<Explosion> = eclairs.read().map(|x| x.0).collect();
    if explosions.is_empty() {
        return;
    }
    for (entite, n, mut nage, mut ordre, mut coque) in &mut navires {
        let Some(t) = catalogue.navire(n.genre) else { continue };
        let portee = |x: &Explosion| x.portee(0.5 * t.souffle[0]) + t.longueur;
        if coque.hors_de_combat() || explosions.iter().all(|x| x.pos.distance(nage.pos) > portee(x)) {
            continue;
        }
        let demi = [nage.cap.cos() * t.longueur / 2.0, nage.cap.sin() * t.longueur / 2.0];
        let points = [-1.0, 0.0, 1.0].map(|k| nage.pos.offset([demi[0] * k, demi[1] * k]));
        let apres = perte_apres(coque.0.perte(), &explosions, &points, t.souffle);
        if apres == coque.0.perte() {
            continue;
        }
        coque.0.entamer(apres);
        info!(numero = n.numero, "navire touché par le souffle : {apres}/255 de sa barre de vie perdue");
        if coque.hors_de_combat() {
            nage.vitesse = 0.0;
            commands.entity(entite).remove::<Feu>();
            if !matches!(*ordre, OrdreNavire::Debarquer | OrdreNavire::MettreATerre { .. }) {
                *ordre = OrdreNavire::Tenir;
            }
        }
    }
}

/// Une fois par seconde, un navire touché, arrêté à un port tenu, demande à ses dépôts les pièces de la seconde ; ailleurs, il
/// n'est pas en réparation.
fn demander(
    (tick, catalogue, escales): (Res<Tick>, Res<Catalogue>, Escales),
    mut navires: Query<(&Navire, Option<&Nage>, &mut Coque)>,
    mut demandes: MessageWriter<Demande>,
) {
    if !tick.0.is_multiple_of(PERIODE) {
        return;
    }
    let touches = navires.iter_mut().filter(|(.., c)| c.0.a_reparer());
    let mut touches: Vec<_> = touches.collect();
    touches.sort_unstable_by_key(|(n, ..)| n.numero);
    for (n, nage, mut coque) in touches {
        let arrete = nage.filter(|x| x.vitesse == 0.0);
        let port = arrete.and_then(|x| escales.port_tenu(x.pos));
        let Some(((k, pos), t)) = port.zip(catalogue.navire(n.genre)) else {
            if coque.0.en_reparation() {
                coque.0.delaisser();
            }
            continue;
        };
        let portee = escales.tenue.lieux.genre(&catalogue, k).map_or(0.0, |t| t.rayon);
        let demandeur = Demandeur::Unite(n.numero);
        for (ressource, quantite) in coque.0.manque(&catalogue, &t.reparation, ALLURE) {
            demandes.write(Demande { demandeur, pos, ressource, secours: None, quantite, portee });
        }
    }
}

/// Pose les pièces livrées : la barre de vie remonte de ce qu'elles permettent.
fn reparer(
    (tick, catalogue): (Res<Tick>, Res<Catalogue>),
    mut livraisons: MessageReader<Livraison>,
    mut navires: Query<(&Navire, &mut Coque)>,
) {
    let touches = navires
        .iter_mut()
        .filter(|(_, c)| c.0.en_reparation())
        .filter_map(|(x, c)| Some((x.numero, &catalogue.navire(x.genre)?.reparation, ALLURE, &mut c.into_inner().0)));
    travail::reparer(&tick, &mut livraisons, touches);
}

#[cfg(test)]
mod tests {
    use beta1_common::catalogue::IMMOBILISE;
    use beta1_common::geo::Pos;

    use super::*;

    #[test]
    fn hors_de_combat_il_ne_fait_plus_que_se_vider() {
        let plage = Pos::new(100, 6800, 0.0, 0.0);
        let touche = |perte| {
            let mut c = Coque::default();
            assert!(c.0.entamer(perte));
            c
        };
        let (a_flot, perdu) = (touche(IMMOBILISE), touche(u8::MAX));
        assert!(a_flot.avariee() && !a_flot.hors_de_combat() && a_flot.permet(3, &Consigne::Rejoindre { but: plage }));
        assert!(!perdu.permet(3, &Consigne::Rejoindre { but: plage }));
        assert!(perdu.permet(3, &Consigne::Debarquer) && perdu.permet(3, &Consigne::Tenir));
        // On le vide par une navette ; l'engin hors de combat, lui, n'en fait plus.
        assert!(perdu.permet(3, &Consigne::Transborder { navire: 3, plage }));
        assert!(!perdu.permet(4, &Consigne::Transborder { navire: 3, plage }));
    }
}
