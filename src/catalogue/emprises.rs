//! Ce que les types de constructions disent de leurs emprises : lesquels passent par-dessus les
//! autres, lesquels se gênent.

use beta1_common::catalogue::TypeConstruction;
use beta1_common::emprise::Emprise;

use crate::constructions::HAUTEUR_OEIL;

/// Une construction qui se pose **par-dessus** les autres et les unités (filet de camouflage,
/// CONSTRUCTIONS.md) : franchissable, ni emplacement d'avion ni hôpital, plus haute que l'œil (elle
/// couvre) ; elle ne gêne aucune construction et aucune ne la gêne, son chantier accepte des
/// unités dans son emprise. Une construction franchissable au ras du sol (zone de poser, emplacement)
/// n'est pas « par-dessus ».
pub fn par_dessus(t: &TypeConstruction) -> bool {
    t.franchissable && t.emplacement.is_none() && t.hopital.is_none() && t.hauteur >= HAUTEUR_OEIL
}

/// Deux constructions `a` et `b` posées sur le même niveau se gênent : leurs emprises se
/// recouvrent, et aucune n'est par-dessus.
pub(crate) fn genent(a: (&TypeConstruction, &Emprise), b: (&TypeConstruction, &Emprise)) -> bool {
    !par_dessus(a.0) && !par_dessus(b.0) && a.1.recouvre(b.1)
}
