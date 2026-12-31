//! Pourquoi un aéronef n'exécute pas un ordre (B-07) : dit au joueur qui l'a donné, et à lui seul. Sans cela, l'ordre partait
//! et rien ne se passait.
//!
//! La simulation ne sait pas qui commande : c'est ici qu'on retient de qui vient le dernier ordre de chaque aéronef.

use std::collections::{BTreeMap, BTreeSet};

use bevy::prelude::*;

use beta1_common::protocol::ServerMessage;

use super::SharedRes;
use crate::aeronefs::{Aeronef, VolRefuse};
use crate::unites::OrdreJoueur;

/// Les refus de ce tick, chacun à l'auteur du dernier ordre de l'aéronef ; rien à personne quand cet ordre vient du
/// serveur (navette, rejeu). `auteurs` : aéronef → connexion.
pub(super) fn dire(
    shared: Res<SharedRes>,
    aeronefs: Query<&Aeronef>,
    (mut ordres, mut refus): (MessageReader<OrdreJoueur>, MessageReader<VolRefuse>),
    mut auteurs: Local<BTreeMap<u32, u64>>,
) {
    if !ordres.is_empty() {
        let vols: BTreeSet<u32> = aeronefs.iter().map(|a| a.numero).collect();
        for o in ordres.read() {
            for n in o.unites.iter().filter(|n| vols.contains(n)) {
                if o.origine == 0 {
                    auteurs.remove(n);
                } else {
                    auteurs.insert(*n, o.origine);
                }
            }
        }
    }
    for r in refus.read() {
        if let Some(auteur) = auteurs.remove(&r.numero) {
            let m = ServerMessage::VolRefuse { aeronef: r.numero, refus: r.refus };
            shared.0.envoyer_a(auteur, m.encode());
        }
    }
}
