//! Restaurations par l'administrateur ([`crate::admin`]) : un état à la fois, pour tous les soldats de la partie, à terre ou
//! à bord.
//!
//! Comme un stock ajusté ([`crate::logistique::ajustements`]), une restauration entre dans la partie à un tick, s'enregistre
//! et se rejoue avec elle ([`crate::enregistrement`]).

use bevy::prelude::*;

use super::{Blessure, Sante};

/// Un état que l'administrateur restaure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EtatRestaure {
    /// Plus personne n'a faim.
    Faim,
    /// Ni soif.
    Soif,
    /// Tous sont reposés.
    Fatigue,
    /// Moral entier : qui fuyait se ressaisit.
    Moral,
    /// Plus d'usure psychologique ni de blessé psychique.
    Usure,
    /// Tous sont indemnes : blessés, opérés, convalescents et blessés de guerre.
    Blessures,
    /// Plus de malade.
    Maladies,
}

impl EtatRestaure {
    /// Tous, à la place de leur numéro dans une partie enregistrée : ajouter à la fin, ne jamais changer l'ordre.
    pub const TOUS: [EtatRestaure; 7] = [
        EtatRestaure::Faim,
        EtatRestaure::Soif,
        EtatRestaure::Fatigue,
        EtatRestaure::Moral,
        EtatRestaure::Usure,
        EtatRestaure::Blessures,
        EtatRestaure::Maladies,
    ];

    /// Son numéro dans une partie enregistrée.
    pub fn numero(self) -> u8 {
        self as u8
    }

    /// La santé `s`, cet état restauré ; le reste ne change pas.
    fn restaurer(self, mut s: Sante) -> Sante {
        match self {
            EtatRestaure::Faim => s.faim = 0.0,
            EtatRestaure::Soif => s.soif = 0.0,
            EtatRestaure::Fatigue => s.fatigue = 0.0,
            EtatRestaure::Moral => s.moral = 1.0,
            EtatRestaure::Usure => (s.usure, s.psychique) = (0.0, 0.0),
            EtatRestaure::Blessures => (s.blessure, s.sang, s.blesse_guerre) = (Blessure::Aucune, 0.0, false),
            EtatRestaure::Maladies => s.malade = None,
        }
        s
    }
}

/// L'administrateur restaure cet état (phase Entrees) ; fait au même tick, pour tous les soldats.
#[derive(Message, Debug, Clone, Copy, PartialEq, Eq)]
pub struct Restauration(pub EtatRestaure);

/// Fait les restaurations de ce tick.
pub(super) fn restaurer(mut lues: MessageReader<Restauration>, mut soldats: Query<&mut Sante>) {
    for &Restauration(etat) in lues.read() {
        let mut nombre = 0_u32;
        for mut s in &mut soldats {
            let voulue = etat.restaurer(*s);
            nombre += u32::from(s.set_if_neq(voulue));
        }
        info!(nombre, "unités restaurées par l'administrateur : {etat:?}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Une personne à qui tout manque.
    fn epuisee() -> Sante {
        Sante {
            fatigue: 0.9,
            moral: 0.1,
            faim: 0.8,
            soif: 0.7,
            usure: 0.9,
            psychique: 50.0,
            malade: Some(0),
            blessure: Blessure::Grave { meurt_au: 9 },
            sang: 1.0,
            blesse_guerre: true,
            experience: 0.4,
            ..Sante::neuve(None)
        }
    }

    fn apres(etats: &[EtatRestaure]) -> Sante {
        let mut app = App::new();
        app.add_message::<Restauration>().add_systems(Update, restaurer);
        let e = app.world_mut().spawn(epuisee()).id();
        app.world_mut().write_message_batch(etats.iter().map(|&x| Restauration(x)));
        app.update();
        *app.world().get::<Sante>(e).unwrap()
    }

    #[test]
    fn chaque_etat_se_restaure_seul() {
        assert_eq!(apres(&[]), epuisee());
        assert_eq!(apres(&[EtatRestaure::Faim]), Sante { faim: 0.0, ..epuisee() });
        assert_eq!(apres(&[EtatRestaure::Moral]), Sante { moral: 1.0, ..epuisee() });
        assert_eq!(apres(&[EtatRestaure::Maladies]), Sante { malade: None, ..epuisee() });
        let gueri = Sante { blessure: Blessure::Aucune, sang: 0.0, blesse_guerre: false, ..epuisee() };
        assert_eq!(apres(&[EtatRestaure::Blessures]), gueri);
        // Tous à la suite : une personne neuve, son expérience gardée.
        assert_eq!(apres(&EtatRestaure::TOUS), Sante { experience: 0.4, ..Sante::neuve(None) });
    }

    #[test]
    fn leurs_numeros_sont_leurs_places() {
        for (k, e) in EtatRestaure::TOUS.into_iter().enumerate() {
            assert_eq!(usize::from(e.numero()), k);
        }
    }
}
