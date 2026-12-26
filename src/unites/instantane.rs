//! L'état des unités, inscrit au registre ([`crate::etat`]).

use bevy::prelude::*;

use beta1_common::codec::{Invalid, Reader, Result, Writer};
use beta1_common::geo::Pos;
use beta1_common::protocol::Obus;

use super::binomes::Binomes;
use super::colonne::{Colonne, ProchaineColonne};
use super::combat::{CoupsEnVol, Feu};
use super::conduite::SansConducteur;
use super::depannage::Attelages;
use super::morsures::EquipagesMordus;
use super::motorises::Motorises;
use super::postes::Postee;
use super::trajet::{EnAttente, EnLecture, Planifications, Trajet};
use super::{
    ABord, Dedans, Etape, EtapeAppro, EtapeCorps, EtapeDepannage, EtapeRavitaillement, EtapeTravail, GroupesEnAttente,
    Intention, Mobile, Mordue, Ordre, ProchaineUnite, Unite,
};
use crate::etat::format::{Sauver, sauver_newtype, sauver_struct};
use crate::etat::{Identite, Inscrire, Rang, Section, lire};

/// Inscrit l'état des unités.
pub fn inscrire(app: &mut App) {
    app.inscrire_entites::<Unite>("unites")
        .inscrire_composant::<Unite, Mobile>("unites.mobile")
        .inscrire_composant::<Unite, Ordre>("unites.ordre")
        .inscrire_composant::<Unite, Intention>("unites.intention")
        .inscrire_composant::<Unite, Trajet>("unites.trajet")
        .inscrire_composant::<Unite, Mordue>("unites.mordue")
        .inscrire_composant::<Unite, Feu>("unites.feu")
        .inscrire_composant::<Unite, Colonne>("unites.colonne")
        .inscrire_composant::<Unite, ABord>("unites.a_bord")
        .inscrire_composant::<Unite, Dedans>("unites.dedans")
        .inscrire_composant::<Unite, Postee>("unites.postee")
        .inscrire_ressource::<ProchaineUnite>("unites.prochaine")
        .inscrire_ressource::<ProchaineColonne>("unites.prochaine_colonne")
        .inscrire_ressource::<GroupesEnAttente>("unites.attente")
        .inscrire_ressource::<CoupsEnVol>("unites.coups")
        .inscrire_ressource::<Attelages>("unites.attelages")
        .inscrire_ressource::<SansConducteur>("unites.sans_conducteur")
        .inscrire_ressource::<EquipagesMordus>("unites.equipages_mordus")
        .inscrire_ressource::<Motorises>("unites.motorises")
        .inscrire_ressource::<Binomes>("unites.binomes")
        .inscrire_ressource::<EnAttente>("unites.itineraires_en_attente")
        .inscrire_ressource::<EnLecture>("unites.buts_en_lecture")
        // Itinéraires en calcul : (unité, but, tick de reprise), relancés pour le même tick.
        .inscrire(
            "unites.itineraires",
            Rang::Reste,
            |p: Res<Planifications>| Section::de(&p.en_cours()),
            |w, r| {
                w.resource::<Planifications>().relancer(&lire::<Vec<(u32, Pos, u64)>>(r)?);
                Ok(())
            },
        );
}

impl Identite for Unite {
    fn numero(&self) -> u32 {
        self.numero
    }
}

sauver_newtype!(ProchaineUnite, ProchaineColonne, GroupesEnAttente, CoupsEnVol);
sauver_struct!(Unite { numero, genre, formation, rang });
sauver_struct!(Mobile { pos, cap, vitesse });
sauver_struct!(Intention { vitesse });
sauver_struct!(Mordue { depuis, au, genre });
sauver_struct!(ABord { vehicule });
sauver_struct!(Dedans { tile, batiment });

impl Sauver for Ordre {
    fn ecrire(&self, w: &mut Writer) {
        match self {
            Ordre::Tenir => w.u8(0),
            Ordre::Rejoindre { but } => {
                w.u8(1);
                but.ecrire(w);
            }
            Ordre::Embarquer { vehicule, but } => {
                w.u8(2);
                vehicule.ecrire(w);
                but.ecrire(w);
            }
            Ordre::Rembarquer { navire, but } => {
                w.u8(18);
                navire.ecrire(w);
                but.ecrire(w);
            }
            Ordre::Batir { zone, rayon, chantier, but } => {
                w.u8(3);
                zone.ecrire(w);
                rayon.ecrire(w);
                chantier.ecrire(w);
                but.ecrire(w);
            }
            Ordre::Approvisionner { zone, rayon, depot, etape, but, depuis } => {
                w.u8(10);
                zone.ecrire(w);
                rayon.ecrire(w);
                depot.ecrire(w);
                etape.ecrire(w);
                but.ecrire(w);
                depuis.ecrire(w);
            }
            Ordre::Entrer { tile, batiment, but } => {
                w.u8(7);
                tile.ecrire(w);
                batiment.ecrire(w);
                but.ecrire(w);
            }
            Ordre::MissionDeFeu { centre, rayon, coups, depuis, obus } => {
                w.u8(8);
                centre.ecrire(w);
                rayon.ecrire(w);
                coups.ecrire(w);
                depuis.ecrire(w);
                (*obus == Obus::Eclairant).ecrire(w);
            }
            Ordre::Decontaminer { zone, but } => {
                w.u8(6);
                zone.ecrire(w);
                but.ecrire(w);
            }
            Ordre::Ravitailler { groupe, depot, etape, but, depuis } => {
                w.u8(5);
                groupe.ecrire(w);
                depot.ecrire(w);
                w.u8(*etape as u8);
                but.ecrire(w);
                depuis.ecrire(w);
            }
            Ordre::TraiterCorps { site, etape, but, depuis } => {
                w.u8(9);
                site.ecrire(w);
                etape.ecrire(w);
                but.ecrire(w);
                depuis.ecrire(w);
            }
            Ordre::Emballer { depot, ressource, quantite, colis, etape, but, depuis } => {
                w.u8(11);
                depot.ecrire(w);
                ressource.ecrire(w);
                quantite.ecrire(w);
                colis.ecrire(w);
                etape.ecrire(w);
                but.ecrire(w);
                depuis.ecrire(w);
            }
            Ordre::Transvaser { vers, etape, but, depuis } => {
                w.u8(12);
                vers.ecrire(w);
                etape.ecrire(w);
                but.ecrire(w);
                depuis.ecrire(w);
            }
            Ordre::Instruire { modele } => {
                w.u8(15);
                modele.ecrire(w);
            }
            Ordre::Eteindre { zone, but } => {
                w.u8(14);
                zone.ecrire(w);
                but.ecrire(w);
            }
            Ordre::Depanner { vehicule, etape, but, depuis } => {
                w.u8(13);
                vehicule.ecrire(w);
                etape.ecrire(w);
                but.ecrire(w);
                depuis.ecrire(w);
            }
            Ordre::RemettreEnRoute { pos, epave, but, travail } => {
                w.u8(16);
                pos.ecrire(w);
                epave.ecrire(w);
                but.ecrire(w);
                travail.ecrire(w);
            }
            Ordre::Poster { construction, but } => {
                w.u8(17);
                construction.ecrire(w);
                but.ecrire(w);
            }
            Ordre::SeRavitailler { depot, but, place } => {
                w.u8(19);
                depot.ecrire(w);
                but.ecrire(w);
                place.ecrire(w);
            }
            Ordre::Charger { depot, ressource, quantite, vers, etape, but, depuis, navette } => {
                w.u8(4);
                navette.ecrire(w);
                depot.ecrire(w);
                ressource.ecrire(w);
                quantite.ecrire(w);
                vers.ecrire(w);
                etape.ecrire(w);
                but.ecrire(w);
                depuis.ecrire(w);
            }
        }
    }
    fn lire(r: &mut Reader) -> Result<Self> {
        Ok(match r.u8()? {
            0 => Ordre::Tenir,
            1 => Ordre::Rejoindre { but: Sauver::lire(r)? },
            2 => Ordre::Embarquer { vehicule: Sauver::lire(r)?, but: Sauver::lire(r)? },
            18 => Ordre::Rembarquer { navire: Sauver::lire(r)?, but: Sauver::lire(r)? },
            3 => Ordre::Batir {
                zone: Sauver::lire(r)?,
                rayon: Sauver::lire(r)?,
                chantier: Sauver::lire(r)?,
                but: Sauver::lire(r)?,
            },
            10 => Ordre::Approvisionner {
                zone: Sauver::lire(r)?,
                rayon: Sauver::lire(r)?,
                depot: Sauver::lire(r)?,
                etape: Sauver::lire(r)?,
                but: Sauver::lire(r)?,
                depuis: Sauver::lire(r)?,
            },
            11 => Ordre::Emballer {
                depot: Sauver::lire(r)?,
                ressource: Sauver::lire(r)?,
                quantite: Sauver::lire(r)?,
                colis: Sauver::lire(r)?,
                etape: Sauver::lire(r)?,
                but: Sauver::lire(r)?,
                depuis: Sauver::lire(r)?,
            },
            12 => Ordre::Transvaser {
                vers: Sauver::lire(r)?,
                etape: Sauver::lire(r)?,
                but: Sauver::lire(r)?,
                depuis: Sauver::lire(r)?,
            },
            14 => Ordre::Eteindre { zone: Sauver::lire(r)?, but: Sauver::lire(r)? },
            15 => Ordre::Instruire { modele: Sauver::lire(r)? },
            16 => Ordre::RemettreEnRoute {
                pos: Sauver::lire(r)?,
                epave: Sauver::lire(r)?,
                but: Sauver::lire(r)?,
                travail: Sauver::lire(r)?,
            },
            17 => Ordre::Poster { construction: Sauver::lire(r)?, but: Sauver::lire(r)? },
            19 => Ordre::SeRavitailler { depot: Sauver::lire(r)?, but: Sauver::lire(r)?, place: Sauver::lire(r)? },
            13 => Ordre::Depanner {
                vehicule: Sauver::lire(r)?,
                etape: Sauver::lire(r)?,
                but: Sauver::lire(r)?,
                depuis: Sauver::lire(r)?,
            },
            6 => Ordre::Decontaminer { zone: Sauver::lire(r)?, but: Sauver::lire(r)? },
            9 => Ordre::TraiterCorps {
                site: Sauver::lire(r)?,
                etape: Sauver::lire(r)?,
                but: Sauver::lire(r)?,
                depuis: Sauver::lire(r)?,
            },
            7 => Ordre::Entrer { tile: Sauver::lire(r)?, batiment: Sauver::lire(r)?, but: Sauver::lire(r)? },
            8 => Ordre::MissionDeFeu {
                centre: Sauver::lire(r)?,
                rayon: Sauver::lire(r)?,
                coups: Sauver::lire(r)?,
                depuis: Sauver::lire(r)?,
                obus: if Sauver::lire(r)? { Obus::Eclairant } else { Obus::Explosif },
            },
            5 => {
                let (groupe, depot) = (Sauver::lire(r)?, Sauver::lire(r)?);
                let etape = match r.u8()? {
                    0 => EtapeRavitaillement::Suivre,
                    1 => EtapeRavitaillement::VersDepot,
                    2 => EtapeRavitaillement::Chargement,
                    _ => return Err(Invalid),
                };
                Ordre::Ravitailler { groupe, depot, etape, but: Sauver::lire(r)?, depuis: Sauver::lire(r)? }
            }
            4 => {
                let navette = Sauver::lire(r)?;
                let (depot, ressource, quantite) = (Sauver::lire(r)?, Sauver::lire(r)?, Sauver::lire(r)?);
                let (vers, etape) = (Sauver::lire(r)?, Sauver::lire(r)?);
                Ordre::Charger {
                    depot,
                    ressource,
                    quantite,
                    vers,
                    etape,
                    but: Sauver::lire(r)?,
                    depuis: Sauver::lire(r)?,
                    navette,
                }
            }
            _ => return Err(Invalid),
        })
    }
}

impl Sauver for EtapeTravail {
    fn ecrire(&self, w: &mut Writer) {
        w.u8(*self as u8);
    }
    fn lire(r: &mut Reader) -> Result<Self> {
        match r.u8()? {
            0 => Ok(EtapeTravail::EnRoute),
            1 => Ok(EtapeTravail::Travail),
            _ => Err(Invalid),
        }
    }
}

impl Sauver for EtapeDepannage {
    fn ecrire(&self, w: &mut Writer) {
        w.u8(*self as u8);
    }
    fn lire(r: &mut Reader) -> Result<Self> {
        Ok(match r.u8()? {
            0 => EtapeDepannage::VersVehicule,
            1 => EtapeDepannage::Attelage,
            2 => EtapeDepannage::VersAtelier,
            _ => return Err(Invalid),
        })
    }
}

impl Sauver for EtapeAppro {
    fn ecrire(&self, w: &mut Writer) {
        w.u8(*self as u8);
    }
    fn lire(r: &mut Reader) -> Result<Self> {
        Ok(match r.u8()? {
            0 => EtapeAppro::Bilan,
            1 => EtapeAppro::VersDepot,
            2 => EtapeAppro::Chargement,
            3 => EtapeAppro::VersZone,
            4 => EtapeAppro::Dechargement,
            _ => return Err(Invalid),
        })
    }
}

impl Sauver for EtapeCorps {
    fn ecrire(&self, w: &mut Writer) {
        w.u8(*self as u8);
    }
    fn lire(r: &mut Reader) -> Result<Self> {
        Ok(match r.u8()? {
            0 => EtapeCorps::Cherche,
            1 => EtapeCorps::Porte,
            2 => EtapeCorps::Collecte,
            3 => EtapeCorps::Retour,
            4 => EtapeCorps::Dechargement,
            _ => return Err(Invalid),
        })
    }
}

impl Sauver for Etape {
    fn ecrire(&self, w: &mut Writer) {
        w.u8(*self as u8);
    }
    fn lire(r: &mut Reader) -> Result<Self> {
        Ok(match r.u8()? {
            0 => Etape::VersA,
            1 => Etape::Chargement,
            2 => Etape::VersB,
            3 => Etape::Dechargement,
            _ => return Err(Invalid),
        })
    }
}
