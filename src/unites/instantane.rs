//! L'état des unités, inscrit au registre ([`crate::etat`]).

use bevy::prelude::*;

use beta1_common::geo::Pos;

use super::binomes::Binomes;
use super::colonne::{Colonne, ProchaineColonne};
use super::combat::{CoupsEnVol, Feu};
use super::conduite::SansConducteur;
use super::consignes_tir::ConsignesTir;
use super::depannage::Attelages;
use super::morsures::EquipagesMordus;
use super::motorises::Motorises;
use super::postes::Postee;
use super::trajet::{EnAttente, EnLecture, Planifications, Trajet};
use super::{
    ABord, Dedans, Etape, EtapeAppro, EtapeCorps, EtapeDepannage, EtapeRavitaillement, EtapeTravail, GroupesEnAttente,
    Intention, Mobile, Mordue, Ordre, ProchaineUnite, Unite,
};
use crate::etat::format::{sauver_enum, sauver_newtype, sauver_struct};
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
        .inscrire_ressource::<ConsignesTir>("unites.consignes_tir")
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

sauver_enum!(Ordre {
    Tenir,
    Rejoindre { but },
    Embarquer { vehicule, but },
    Rembarquer { navire, but },
    Entrer { tile, batiment, but },
    Batir { zone, rayon, chantier, but },
    Charger { depot, ressource, quantite, vers, etape, but, depuis, navette },
    Decontaminer { zone, but },
    MissionDeFeu { centre, rayon, coups, depuis, obus },
    TraiterCorps { site, etape, but, depuis },
    Instruire { modele },
    Approvisionner { zone, rayon, depot, etape, but, depuis },
    Ravitailler { groupe, depot, etape, but, depuis },
    Emballer { depot, ressource, quantite, colis, etape, but, depuis },
    Transvaser { vers, etape, but, depuis },
    Eteindre { zone, but },
    Depanner { vehicule, etape, but, depuis },
    RemettreEnRoute { pos, epave, but, travail },
    Poster { construction, but },
    SeRavitailler { depot, but, place },
    Decharger { vers, etape, but, depuis },
});
sauver_enum!(EtapeRavitaillement { Suivre, VersDepot, Chargement });

sauver_enum!(EtapeTravail { EnRoute, Travail });
sauver_enum!(EtapeDepannage { VersVehicule, Attelage, VersAtelier });
sauver_enum!(EtapeAppro { Bilan, VersDepot, Chargement, VersZone, Dechargement });
sauver_enum!(EtapeCorps { Cherche, Porte, Collecte, Retour, Dechargement });
sauver_enum!(Etape { VersA, Chargement, VersB, Dechargement });
