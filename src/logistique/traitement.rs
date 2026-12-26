//! Traitement des corps (A-16) : ce que font l'incinérateur et la fosse commune des corps qu'on
//! porte à leur dépôt.
//!
//! Les deux se ressemblent : un dépôt, un débit. L'**incinérateur** brûle un combustible, fait de la
//! **fumée** ([`Fumee`], tant qu'il brûle) et ne se remplit jamais ; la **fosse commune** se remplit
//! ([`Traites::plein`]) et n'en reçoit plus. Qui y porte les corps : [`crate::unites::traitement`].

use bevy::prelude::*;

use beta1_common::protocol::TICKS_PER_SECOND;

use super::{Cargaison, Depot, EtapeFinie, Ferme, PERIODE_LIEUX, VIDE, emballage, fret};
use crate::app::Tick;
use crate::catalogue::Catalogue;
use crate::constructions::Construction;
use crate::incendies::Fumee;
use crate::unites::traitement::{Apport, CorpsApportes};
use crate::unites::{EtapeCorps, Mobile, Ordre, Unite};

/// Un camion affecté à un site y décharge ses corps à moins de cela (m) de son dépôt.
const PORTEE_SITE: f32 = 50.0;
/// Corps sous lequel un dépôt n'en a plus un entier (les déchargements se font au débit).
const PRESQUE_UN: f32 = 1.0 - 1e-3;

/// Ce que le dépôt d'un site de traitement a de plus qu'un autre.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Traites {
    /// Avancement du corps en cours, de 0 à 1.
    pub progres: f32,
    /// Corps brûlés, ou mis en terre.
    pub corps: u32,
    /// Corps que reçoit au plus une fosse commune ; `None` : un incinérateur.
    pub capacite: Option<u32>,
}

impl Traites {
    /// Site neuf : une fosse de cette capacité, ou un incinérateur.
    pub fn neuf(capacite: Option<u32>) -> Traites {
        Traites { progres: 0.0, corps: 0, capacite }
    }

    /// Corps qu'une fosse peut encore mettre en terre ; `None` : un incinérateur, sans limite.
    pub fn reste(&self) -> Option<u32> {
        self.capacite.map(|c| c.saturating_sub(self.corps))
    }

    /// Une fosse pleine.
    pub fn plein(&self) -> bool {
        self.reste() == Some(0)
    }
}

/// Corps brûlés dans les incinérateurs depuis le début (D-04, bandeau) ; ceux des fosses n'en sont
/// pas.
#[derive(Resource, Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Incineres(pub u64);

crate::etat::format::sauver_newtype!(Incineres);
crate::etat::format::sauver_struct!(Traites { progres, corps, capacite });

/// Les corps qu'apportent les équipes d'un site : à son dépôt, ou sur le plateau de son camion.
pub(super) fn apporter_corps(
    catalogue: Res<Catalogue>,
    mut lus: MessageReader<CorpsApportes>,
    mut depots: Query<&mut Depot, Without<Ferme>>,
    mut vehicules: Query<(&Unite, &mut Cargaison)>,
) {
    let apports: Vec<_> = lus.read().copied().collect();
    let Some(r) = catalogue.sante().map(|s| s.corps).filter(|_| !apports.is_empty()) else { return };
    for x in apports {
        let q = f32::from(x.nombre);
        match x.vers {
            Apport::Depot(n) => {
                if let Some(mut d) = depots.iter_mut().find(|d| d.numero == n) {
                    d.ajouter(r, q);
                }
            }
            Apport::Vehicule(n) => {
                if let Some((u, mut c)) = vehicules.iter_mut().find(|(u, _)| u.numero == n)
                    && let Some(f) = fret(&catalogue, u)
                {
                    c.ajouter(&catalogue, &f, r, q);
                }
            }
        }
    }
}

/// Les camions d'un site à l'étape du déchargement posent leurs corps à son dépôt, au débit de leur
/// fret ; vides, ils l'annoncent ([`EtapeFinie`]).
pub(super) fn decharger_corps(
    catalogue: Res<Catalogue>,
    mut vehicules: Query<(&Unite, &Mobile, &Ordre, &mut Cargaison)>,
    mut depots: Query<&mut Depot, Without<Ferme>>,
    mut finies: MessageWriter<EtapeFinie>,
) {
    let Some(r) = catalogue.sante().map(|s| s.corps) else { return };
    let mut liste: Vec<_> = vehicules
        .iter_mut()
        .filter(|(_, _, o, _)| matches!(o, Ordre::TraiterCorps { etape: EtapeCorps::Dechargement, .. }))
        .collect();
    if liste.is_empty() {
        return;
    }
    liste.sort_by_key(|(u, ..)| u.numero);
    for (u, m, o, c) in liste.iter_mut() {
        let Ordre::TraiterCorps { site, depuis, .. } = **o else { continue };
        let fin = EtapeFinie { unite: u.numero, depuis };
        let depot = depots.iter_mut().find(|d| d.construction == Some(site) && m.pos.distance(d.pos) <= PORTEE_SITE);
        let (Some(f), Some(mut d)) = (fret(&catalogue, u), depot) else {
            finies.write(fin);
            continue;
        };
        let pose = c.retirer(r, emballage::debits(&catalogue, &f, r).vrac);
        d.ajouter(r, pose);
        if c.quantite(r) <= VIDE {
            info!(numero = u.numero, "véhicule : corps déchargés au site {site}");
            finies.write(fin);
        }
    }
}

/// Une fois par seconde, chaque site traite les corps de son dépôt, à son débit, tant qu'il a son
/// combustible et de la place ; sans rien à traiter, il ne prend pas d'avance.
pub(super) fn traiter(
    tick: Res<Tick>,
    catalogue: Res<Catalogue>,
    constructions: Query<&Construction>,
    mut depots: Query<&mut Depot, Without<Ferme>>,
    mut incineres: ResMut<Incineres>,
    mut fumees: MessageWriter<Fumee>,
) {
    if !tick.0.is_multiple_of(PERIODE_LIEUX) {
        return;
    }
    let Some(r) = catalogue.sante().map(|s| s.corps) else { return };
    let mut liste: Vec<Mut<Depot>> = depots.iter_mut().filter(|d| d.traites.is_some()).collect();
    liste.sort_by_key(|d| d.numero);
    for mut d in liste {
        let Some(mut x) = d.traites else { continue };
        let Some(t) = constructions
            .iter()
            .find(|c| Some(c.numero) == d.construction)
            .and_then(|c| catalogue.construction(c.genre))
            .and_then(|t| t.traitement)
        else {
            continue;
        };
        let peut = |d: &Depot, x: &Traites| {
            !x.plein() && d.quantite(r) >= PRESQUE_UN && t.combustible.is_none_or(|(b, q)| d.disponible(b) >= q)
        };
        if !peut(&d, &x) {
            if x.progres > 0.0 {
                d.traites = Some(Traites { progres: 0.0, ..x });
            }
            continue;
        }
        if t.fumee > 0.0 {
            fumees.write(Fumee { de: d.pos, portee: Some(t.fumee) });
        }
        x.progres += t.debit * PERIODE_LIEUX as f32 / (TICKS_PER_SECOND as f32 * 3600.0);
        while x.progres >= 1.0 && peut(&d, &x) {
            d.puiser(r, 1.0);
            if let Some((b, q)) = t.combustible {
                d.puiser(b, q);
            }
            x.progres -= 1.0;
            x.corps += 1;
            if !t.fosse() {
                incineres.0 += 1;
            } else if x.plein() {
                info!("fosse commune {} pleine : {} corps", d.numero, x.corps);
            }
        }
        x.progres = x.progres.min(1.0);
        d.traites = Some(x);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn une_fosse_se_remplit_pas_un_incinerateur() {
        let fosse = Traites { corps: 499, ..Traites::neuf(Some(500)) };
        assert_eq!((fosse.reste(), fosse.plein()), (Some(1), false));
        assert!(Traites { corps: 500, ..fosse }.plein());
        let four = Traites { corps: u32::MAX, ..Traites::neuf(None) };
        assert_eq!((four.reste(), four.plein()), (None, false));
    }
}
