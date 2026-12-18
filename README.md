# beta1-server

Serveur de simulation de [La Bataille de France](https://labatailledefrance.fr), jeu de reconquête de la France face aux zombies. C'est lui qui fait vivre le monde, vingt fois par seconde : zombies, unités, véhicules, aéronefs, logistique, constructions, feu, météo réelle, santé des soldats (moral, fatigue, blessures, maladies, usure). Il fait autorité : le [client](https://github.com/labatailledefrance/beta1-client) s'y connecte en WebSocket, affiche ce qu'il reçoit et envoie les ordres des joueurs, sans rien simuler lui-même.

Il est écrit en Rust avec le moteur [Bevy](https://bevyengine.org), sans rendu graphique. Le code qu'il partage avec le client et la chaîne de données (protocole, formats des fichiers) est dans [beta1-common](https://github.com/labatailledefrance/beta1-common).

## Structure

```
src/
  main.rs             options de la ligne de commande, démarrage
  app.rs              la simulation : un tick et l'ordre de ses phases
  catalogue/          chargement et validation des mods
  tiles/              terrain du monde, lu dans les tiles de la chaîne de données ; tiles
                      actives : bail renouvelé chaque seconde, désactivation après 60 s
  routes/             recherche de chemin : réseau routier national, grille à pied
  zombies/            peuplement par lots, rangement, errance, perception, poursuite
  commandement.rs     organigramme des formations, ordres décomposés par le chef
  unites/             unités : ordres, trajets, tir, colonnes de véhicules, incinération
  aeronefs/           hélicoptères et avions, ponts d'envol des navires, navette de largage
  navigation/         carte marine (profondeurs, dangers) et routes des navires
  navires.rs,
  navettes.rs         navires, engins de débarquement et leurs navettes vers la grève
  logistique.rs …     un fichier par autre domaine : logistique, véhicules, constructions,
                      feu, frappes aériennes, corps, santé, alertes, météo, hash d'état,
                      vue contrôle (zombies et cadavres par commune, totaux de la partie)
  sauvegarde/         instantanés du monde, reprise au redémarrage, archives des mondes finis
  reseau.rs, reseau/  WebSocket, handshake, envoi de l'état à chaque client
mods/base/            contenu du jeu : un fichier TOML par objet (unités, armes, ressources,
                      aéronefs, navires, scénario, régiments, formations, règles de santé,
                      surcharges de marée…),
                      textes en Fluent dans locales/fr/
schema/               JSON Schemas des fichiers de mods, pour l'autocomplétion dans l'éditeur
tests/                tests d'intégration
examples/pilote.rs    pilote d'essai : joue une suite d'ordres contre un serveur local
                      (`cargo run --release --example pilote`, commandes en tête du fichier)
Dockerfile            image de conteneur du serveur
```

Chaque domaine est un plugin Bevy : il n'écrit que ses propres données et parle aux autres par messages. Ce qui *décrit* le jeu est dans les mods, en TOML ; ce qui le *fait tourner* est en Rust. La simulation est déterministe : quel que soit le nombre de threads, les mêmes ticks donnent le même hash d'état (une empreinte de tout le monde simulé).

## Utilisation

```
cargo run --release -- --listen 127.0.0.1:7425 --tiles /chemin/vers/une/publication
```

| Option | Rôle | Défaut |
|---|---|---|
| `--listen ADRESSE` | Adresse d'écoute du WebSocket, en clair : en production, le TLS est porté par un reverse proxy, qui sert aussi les données sur le même hôte (le client n'accepte que HTTPS, hors variables d'essai). Le même port répond à `GET /etat` (empreinte du protocole, joueurs, scénario, cadence du temps, tiles actives), que le menu du client lit sans rejoindre la partie, et à `GET /catalogue` (catalogue et affichage du handshake, pour la scène du fond du menu) | `0.0.0.0:7425` |
| `--threads N` | Threads de la simulation | `16` |
| `--entete-ip EN-TETE` | En-tête HTTP de l'adresse du client posé par le reverse proxy de confiance (`x-real-ip` derrière Traefik) : l'identité d'un votant aux votes sur les frappes nucléaires ; sans lui, l'adresse du pair TCP | aucun |
| `--mods DOSSIER` ou `MODS` | Dossier des mods, un sous-dossier par mod | `mods` (`/mods` dans l'image) |
| `--mod ID,…` | Mods à charger, dans l'ordre (dépendances d'abord) ; un mod chargé plus tard remplace les objets de même identifiant | `base` |
| `--scenario ID` | Scénario à jouer, pris dans les mods | `officiel` |
| `--tiles DOSSIER` ou `TILES` | Publication de tiles produite par [beta1-datachain](https://github.com/labatailledefrance/beta1-datachain) | aucune : tout est mer |
| `--meteo FICHIER` ou `METEO` | Prévisions météo (`meteo.bin`, produit par beta1-datachain), relues quand le fichier change | aucune : météo calme |
| `--sauvegardes DOSSIER` ou `SAUVEGARDES` | Instantanés du monde, écrits toutes les 5 min (les 3 derniers gardés) ; au démarrage, le serveur reprend le plus récent s'il vient du même monde ; le dernier d'un monde fini est archivé dans `archives/`, jamais repris, à vider par l'opérateur | aucun instantané |
| `--depart MS` | Essais : heure UTC du tick 0, en millisecondes depuis 1970 (midi, par exemple, pour y voir clair) | l'heure du démarrage ; ignorée à la reprise d'un instantané |
| `--check` | Valide les mods et l'ordre des systèmes, puis sort | |
| `--vitesse N` | Essais locaux seulement (écoute sur 127.0.0.1 ou ::1, sans `--sauvegardes`) : le temps va N fois plus vite (de 1 à 16) | `1` |
| `--banc INSTANTANE` | Banc d'essai : reprend cet instantané même s'il vient d'un autre exécutable (même catalogue, mêmes tiles), sans écrire d'instantané ; bilan des ticks au journal chaque minute | |
| `--determinism N` | Exécute N ticks d'un coup, affiche le hash d'état, puis sort | |
| `--schema DOSSIER` | Écrit les JSON Schemas des fichiers de mods, puis sort | |
| `RUST_LOG` | Filtre des journaux (`warn`, `debug`, `beta1_server=debug`…) | `info` |
| `--help`, `--version` | Aide, version | |

Le monde avance en temps réel : le tick 0 est l'heure du démarrage, recalée à la reprise d'un instantané (le monde dort pendant l'arrêt). Pour jouer en local, le client se connecte avec `LBDF_WS=ws://127.0.0.1:7425` (voir le [README du client](https://github.com/labatailledefrance/beta1-client/blob/main/README.md)). Le déploiement en production (Kubernetes, chart Helm) est décrit dans [beta1-helm](https://github.com/labatailledefrance/beta1-helm/blob/main/README.md).

## Compilation

Prérequis : Rust, installé par [rustup](https://rustup.rs). La version exacte de la chaîne (avec rustfmt et clippy) est fixée par `rust-toolchain.toml` ; rustup l'installe seul au premier `cargo`. Aucune bibliothèque système n'est nécessaire, seulement un compilateur C pour l'édition de liens (paquet `build-essential` sous Debian ou Ubuntu). La première compilation télécharge beta1-common depuis GitHub, au tag fixé dans `Cargo.toml`.

```
cargo build --release            # binaire : target/release/beta1-server
cargo build --profile rapide     # comme release, sans LTO : plus rapide à compiler, pour itérer
cargo test
cargo fmt --check && cargo clippy --all-targets -- -D warnings
```

La CI vérifie aussi les mods et le déterminisme :

```
target/release/beta1-server --check
target/release/beta1-server --determinism 2000 --threads 1    # même hash…
target/release/beta1-server --determinism 2000 --threads 16   # …qu'ici
```

Banc d'essai : `cargo build --release --features profilage` ajoute au bilan des ticks (une ligne du journal par minute : durées et cœurs par phase) le temps de chaque système ; avec `--banc INSTANTANE`, on mesure ainsi une version du code sur l'instantané d'une partie réelle.

Après une modification des types d'objets des mods, régénérer les schémas avec `cargo run -- --schema schema` (un test vérifie que `schema/` est à jour). L'image se construit avec `docker build .` ; ses images de base viennent de `dhi.io`, qui demande un `docker login dhi.io`.

## Licence

AGPL-3.0-or-later ([LICENSE](LICENSE)). Pour contribuer : [CONTRIBUTING.md](https://github.com/labatailledefrance/.github/blob/main/CONTRIBUTING.md).
