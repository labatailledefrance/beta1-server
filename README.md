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
                      actives : bail renouvelé chaque seconde, désactivation après 60 s ;
                      terrain d'un but lointain, lu sans activer sa tile
  routes/             recherche de chemin : réseau routier national, grille à pied
  zombies/            peuplement par lots, rangement, errance, perception, poursuite
  commandement.rs     organigramme des formations, ordres décomposés par le chef
  unites/             unités : ordres, trajets, tir, colonnes de véhicules, incinération
  aeronefs/           hélicoptères et avions, ponts d'envol des navires, soutes, treuil, parachutistes,
                      navette de largage, héliportage, ravitaillement en vol
  navigation/         carte marine (profondeurs, dangers) et routes des navires
  navires.rs,
  navires/            navires, carburant, canon, armes de bord, haute mer, engins de débarquement et leurs
                      navettes
  rails.rs, rails/    réseau ferré national, voies coupées et réparées, itinéraires des trains
  trains.rs, trains/  trains : ordres, conduite, embarquement en gare, wagons de fret
  quais.rs, rampe.rs  monter à bord et descendre : port ou gare, rampe d'un avion de transport
  fret.rs             règles communes du fret, sur l'eau et sur les rails
  explosions.rs       une explosion, un seul événement : chaque domaine en applique l'effet
  batiments.rs,
  batiments/          dégâts et feu des bâtiments
  logistique.rs …     un fichier par autre domaine : logistique, véhicules, constructions,
                      feu, frappes aériennes, corps, santé, alertes, météo, hash d'état,
                      vue contrôle (zombies et cadavres par commune, totaux de la partie)
  etat/               registre de l'état : chaque domaine y inscrit ce qu'il simule, d'où
                      viennent l'instantané, la reprise et le hash d'état
  sauvegarde/         fichiers des instantanés, reprise au redémarrage, archives des mondes finis
  enregistrement.rs,
  enregistrement/     ordres et autres entrées d'une partie, tick par tick, et leur rejeu
  reseau.rs, reseau/  WebSocket, handshake, envoi de l'état à chaque client, routes HTTP
  admin.rs, admin/    panneau d'administration, une page web que seule la machine du serveur atteint
  identite.rs         adresse d'un joueur derrière le reverse proxy (sa voix aux votes) et son
                      pseudonyme au journal
  telemetrie.rs,
  telemetrie/         journal (heure et tick en tête de ligne), son filtre à chaud, télémétrie
                      OpenTelemetry (métriques, journaux, traces des ticks lents)
  profilage.rs        temps passé dans chaque système (`--profilage`)
  suivi.rs            ce que fait une entité choisie, tick par tick, au journal
  releve.rs           ce que contient le monde, compté pour les métriques des domaines
mods/base/            contenu du jeu : un fichier TOML par objet (unités, armes, ressources,
                      aéronefs, navires, scénario, régiments, formations, règles de santé,
                      fleuves navigables, surcharges de marée et de bâtiments, tutoriels…),
                      textes en Fluent dans locales/fr/, assets déclarés dans assets.toml
schema/               JSON Schemas des fichiers de mods, pour l'autocomplétion dans l'éditeur
tests/essais/         tests d'intégration, un seul binaire : un fichier par sujet, inscrit dans main.rs
examples/pilote.rs    pilote d'essai : joue une suite d'ordres contre un serveur local
                      (`cargo run --release --example pilote`, commandes en tête du fichier)
examples/banc/        banc de référence, chronométré, toujours les mêmes parties : un combat dans Brest, un feu de
                      lande à Ouessant, la partie officielle sous les obus
examples/partie.rs    enregistre ce qu'un joueur reçoit au début d'une partie, que rejouent les essais du client
Dockerfile            image de conteneur du serveur
```

Chaque domaine est un plugin Bevy : il n'écrit que ses propres données et parle aux autres par messages. Ce qui *décrit* le jeu est dans les mods, en TOML ; ce qui le *fait tourner* est en Rust. La simulation est déterministe : quel que soit le nombre de threads, les mêmes ticks donnent le même hash d'état (une empreinte de tout le monde simulé).

Un domaine inscrit chaque donnée de son état une fois, dans son plugin (`app.inscrire_ressource::<Corps>("corps")`) : elle est alors sauvée, reprise et hachée. Un message écrit après ses lecteurs, donc lu au tick suivant, s'inscrit aussi (`inscrire_messages`). `tests/essais/etat.rs` échoue quand une nouvelle donnée ou un tel message n'est ni inscrit, ni déclaré hors de l'état.

## Utilisation

```
cargo run --release -- --listen 127.0.0.1:7425 --tiles /chemin/vers/une/publication
```

| Option | Rôle | Défaut |
|---|---|---|
| `--listen ADRESSE` | Adresse d'écoute du WebSocket, en clair : en production, le TLS est porté par un reverse proxy, qui sert aussi les données sur le même hôte (le client n'accepte que HTTPS, hors variables d'essai). Le même port répond à `GET /etat` (empreinte du protocole, joueurs, scénario, cadence du temps, tiles actives, bilan de la partie : zombies et communes), que le menu du client lit sans rejoindre la partie et qu'un site d'un autre domaine peut lire, et à `GET /catalogue` (catalogue et affichage du handshake, pour la scène du fond du menu) | `0.0.0.0:7425` |
| `--admin ADRESSE` ou `LBDF_ADMIN` | Adresse du panneau d'administration, `127.0.0.1` ou `[::1]` seulement (voir « Administrer ») ; `off` : pas de panneau | `127.0.0.1:7426` |
| `--threads N` | Threads de la simulation | `16` |
| `--entete-ip EN-TETE` | En-tête HTTP de l'adresse du client posé par le reverse proxy de confiance (`x-real-ip` derrière Traefik) : l'identité d'un votant aux votes sur les frappes nucléaires (une voix par adresse IPv4, par réseau /64 en IPv6) ; sans lui, l'adresse du pair TCP | aucun |
| `LBDF_PREUVE_PROXY` (ou `--preuve-proxy SECRET`, lisible dans la liste des processus) | Secret d'au moins 32 caractères que le reverse proxy joint à chaque connexion, dans l'en-tête `x-lbdf-preuve` : `--entete-ip` n'est alors cru que d'une connexion qui le porte, et ce qui joint le serveur sans passer par le proxy n'a qu'une voix | aucun : l'en-tête est cru de tout pair, avec un avertissement au journal |
| `--mods DOSSIER` ou `MODS` | Dossier des mods, un sous-dossier par mod | `mods` (`/mods` dans l'image) |
| `--mod ID,…` | Mods à charger, dans l'ordre (dépendances d'abord) ; un mod chargé plus tard remplace les objets de même identifiant | `base` |
| `--scenario ID` | Scénario à jouer, pris dans les mods ; un autre demande une autre saison | `officiel` |
| `--saison NOM` ou `LBDF_SAISON` | Saison de la partie, un nom au choix : la changer remet le monde à zéro, la partie finie archivée ; redémarrer sans la changer la reprend | `1` |
| `--tiles DOSSIER` ou `TILES` | Publication de tiles produite par [beta1-datachain](https://github.com/labatailledefrance/beta1-datachain) | aucune : tout est mer |
| `--meteo FICHIER` ou `METEO` | Prévisions météo (`meteo.bin`, produit par beta1-datachain), relues quand le fichier change | aucune : météo calme |
| `--sauvegardes DOSSIER` ou `SAUVEGARDES` | Instantanés du monde, écrits régulièrement (`--instantanes-periode`), les plus récents gardés (`--instantanes-gardes`), et un dernier à l'arrêt demandé (SIGTERM, Ctrl+C) ; au démarrage, le serveur reprend le plus récent de la saison, même écrit par une version plus ancienne (voir « Mettre à jour ») ; le dernier d'un monde fini est archivé dans `archives/`, jamais repris, à vider par l'opérateur ; les ordres de chaque partie y sont aussi enregistrés, dans `ordres/` (voir « Parties enregistrées ») | aucun instantané |
| `--instantanes-periode MINUTES` ou `LBDF_INSTANTANES_PERIODE` | Un instantané toutes les N minutes (de 1 à 1 440) | `5` |
| `--instantanes-gardes N` ou `LBDF_INSTANTANES_GARDES` | Instantanés du monde gardés, les plus récents (de 1 à 1 000) ; l'archive d'un monde fini ne compte pas | `3` |
| `--joueurs-max N` ou `LBDF_JOUEURS_MAX` | Joueurs connectés au plus ; au-delà, le handshake répond « serveur plein » ; `GET /etat` le donne (`joueurs_max`) | `0` : sans limite |
| `--debit-client OCTETS` ou `LBDF_DEBIT_CLIENT` | Débit visé par client, en octets par seconde (de 10 000 à 1 000 000) : les budgets d'envoi de chaque message (zombies, densités, feux, corps, dégâts, constructions, itinéraires) en suivent | `60000` |
| `--depart MS` | Essais : heure UTC du tick 0, en millisecondes depuis 1970 (midi, par exemple, pour y voir clair) | l'heure du démarrage ; ignorée à la reprise d'un instantané |
| `--check` | Valide les mods et l'ordre des systèmes, puis sort | |
| `--vitesse N` | Essais locaux seulement (écoute sur 127.0.0.1 ou ::1, sans `--sauvegardes`) : le temps va N fois plus vite (de 1 à 16) | `1` |
| `--partie-gardee` | Avant une mise à jour : reprend la partie de `--sauvegardes` sans la jouer, puis sort, en échec si elle n'est pas gardée ; n'écrit rien (voir « Mettre à jour ») | |
| `--banc INSTANTANE` | Banc d'essai : reprend cet instantané même s'il vient d'une autre saison (même format d'instantané, même catalogue, mêmes tiles), sans écrire d'instantané ; bilan des ticks au journal chaque minute | |
| `--rejeu DOSSIER` | Rejoue une partie enregistrée, puis sort (voir « Parties enregistrées ») | |
| `--determinism N` | Exécute N ticks d'un coup, affiche le hash d'état, puis sort | |
| `--schema DOSSIER` | Écrit les JSON Schemas des fichiers de mods, puis sort | |
| `RUST_LOG` | Filtre des journaux (`warn`, `debug`, `beta1_server=debug`…) | `info` |
| `LBDF_JOURNAL_FILTRE` | Fichier d'un filtre à la même syntaxe, relu toutes les 5 s : il remplace `RUST_LOG` sans redémarrer (voir « Télémétrie ») | aucun |
| `LBDF_JOURNAL_SUIVI` | Fichier des numéros d'entités à suivre, relu toutes les 5 s (voir « Suivre une entité ») | aucun |
| `--otel` ou `LBDF_OTEL=1` | Télémétrie : journaux, métriques et traces exportés en OpenTelemetry (voir « Télémétrie ») | éteinte |
| `--profilage` ou `LBDF_PROFILAGE=1` | Chronomètre chaque système : au bilan des ticks, aux métriques et aux traces des ticks lents | éteint |
| `--help`, `--version` | Aide, version | |

Le monde avance en temps réel : le tick 0 est l'heure du démarrage, recalée à la reprise d'un instantané (le monde dort pendant l'arrêt). Pour jouer en local, le client se connecte avec `LBDF_WS=ws://127.0.0.1:7425` (voir le [README du client](https://github.com/labatailledefrance/beta1-client/blob/main/README.md)). Le déploiement en production (Kubernetes, chart Helm) est décrit dans [beta1-helm](https://github.com/labatailledefrance/beta1-helm/blob/main/README.md).

### Administrer

Le panneau d'administration montre les joueurs et les dépôts : exclure un joueur, changer un stock, libérer un régiment, écrire à tous. Il n'a pas de mot de passe : il n'écoute que la machine du serveur, et qui peut l'atteindre peut tout y faire. Sur Kubernetes, ouvrir `http://127.0.0.1:7426` après :

```
kubectl -n labatailledefrance port-forward statefulset/server 7426
```

### Mettre à jour

Une nouvelle version du serveur **reprend la partie en cours**, même écrite par une version plus ancienne. Le contenu peut avoir changé (un objet de plus, une valeur réglée) : chaque objet de `base` garde son numéro, écrit dans `mods/base/numeros.toml`. Les tiles, le scénario et la saison, eux, restent les mêmes.

Si elle ne sait pas la reprendre, elle refuse de démarrer et dit pourquoi : la partie reste intacte, et l'ancienne version la reprend. Pour commencer une partie neuve, changer de saison. Pour le savoir avant d'arrêter l'ancienne version, lancer la nouvelle sur le même dossier d'instantanés, avec les mêmes options :

```
beta1-server --partie-gardee --sauvegardes DOSSIER --tiles DOSSIER --saison NOM
```

Elle reprend vraiment la partie, sans la jouer, et la compare à l'instantané. Elle sort en succès si tout y est, en échec avec la raison sinon, sans rien écrire.

## Télémétrie

Allumée (`LBDF_OTEL=1`), le serveur exporte ses journaux, ses métriques et ses traces en OTLP HTTP (protobuf, sans TLS) vers la destination des variables standard d'OpenTelemetry : `OTEL_EXPORTER_OTLP_ENDPOINT` (défaut `http://localhost:4318`), `OTEL_EXPORTER_OTLP_HEADERS`, `OTEL_RESOURCE_ATTRIBUTES` (par exemple `deployment.environment.name=prod`), `OTEL_SERVICE_NAME` (défaut `lbdf-serveur`), `OTEL_METRIC_EXPORT_INTERVAL` (défaut 10 s). Chaque journal porte le tick (`lbdf.tick`) ; la ressource porte la version du serveur (`service.version`, celle des instantanés) et le scénario (`lbdf.scenario`). Rien de la télémétrie n'entre dans la simulation : le hash d'état est le même, allumée ou non.

| Métrique | Ce qu'elle mesure |
|---|---|
| `lbdf.tick`, `lbdf.tick.duree` | tick en cours ; durée d'un tick (histogramme, budget de 50 ms) |
| `lbdf.phase.duree`, `lbdf.phase.cpu` | durée de chaque phase ; son temps de calcul (son taux : les cœurs occupés), estimé d'après un tick sur dix-neuf, attribut `phase` |
| `lbdf.cadence`, `lbdf.monde.retard` | cadence du temps en pour cent ; retard du monde sur l'heure réelle |
| `lbdf.tache.attente` | attente d'une tâche de fond au tick de son résultat, attribut `tache` |
| `lbdf.systeme.temps` | temps passé dans chaque système, attribut `systeme`, ajouté chaque minute ; avec `--profilage` seulement |
| `lbdf.entites`, `lbdf.tiles.actives` | entités du monde ; tiles actives |
| `lbdf.joueurs`, `lbdf.connexions`, `lbdf.deconnexions` | joueurs connectés ; handshakes (`issue`) ; départs (`raison`) |
| `lbdf.reseau.octets_emis`, `lbdf.reseau.messages_emis`, `lbdf.reseau.octets_recus`, `lbdf.reseau.messages_recus` | trafic par type de message, attribut `message` |
| `lbdf.client.debit`, `lbdf.client.file` | débit envoyé à chaque client et sa file d'envoi, mesurés chaque seconde |
| `lbdf.client.retard`, `lbdf.client.liaison` | retard des messages sur le lien de chaque client, hors distance ; temps passé à chaque niveau de liaison, attribut `niveau` (`libre`, `lointain_ralenti`, `tiles_une_a_une`, `proche_ralenti`, `engorgee`) |
| `lbdf.reseau.envois_perdus`, `lbdf.ordres.perdus` | messages perdus (file d'un client pleine) ; ordres perdus (rate limit, file pleine) |
| `lbdf.http.requetes` | requêtes `GET /etat` et `GET /catalogue`, attribut `route` |
| `lbdf.instantane.duree`, `lbdf.instantane.age`, `lbdf.instantane.taille`, `lbdf.instantanes` | écriture des instantanés : durée, âge du dernier, taille, issues |
| `lbdf.processus.cpu`, `lbdf.processus.memoire` | temps de calcul et mémoire résidente du processus |

D'autres métriques comptent ce que contient le monde, relevé toutes les 10 s, seulement quand la télémétrie est allumée :

| Métrique | Ce qu'elle compte |
|---|---|
| `lbdf.zombies`, `lbdf.zombies.elimines` | zombies en vie, attribut `etat` (`inerte`, `errance`, `chasse`, `attire`, `batiment`, `a_placer`) ; éliminés depuis le début de la partie |
| `lbdf.corps`, `lbdf.corps.incineres` | corps au sol ; incinérés depuis le début de la partie |
| `lbdf.communes` | communes, attribut `etat` (`zombies`, `cadavres`, `reprise`, `vide`) |
| `lbdf.unites` | unités du monde, attribut `genre` (`fantassin`, `civil`, `vehicule`, `aeronef`, `navire`, `train`) |
| `lbdf.colons` | colons, attribut `etat` (`travaille`, `malade`, `disponible`) |
| `lbdf.depots`, `lbdf.depots.stocks` | dépôts ; leurs stocks ajoutés, attribut `ressource` |
| `lbdf.constructions` | constructions, attribut `etat` (`chantier`, `bloquee`, `batie`) |
| `lbdf.centrales`, `lbdf.usines` | centrales (`marche`, `arret`) ; usines, attribut `etat` : en marche, ou ce qui les arrête |
| `lbdf.feu.cases`, `lbdf.feu.batiments` | cases de végétation et bâtiments en feu ou brûlés, attribut `etat` |
| `lbdf.alertes` | alertes en cours, telles que les joueurs les voient, attribut `genre` |
| `lbdf.taches` | calculs de fond en cours, attribut `tache` |
| `lbdf.meteo.age` | âge du calcul des prévisions météo |

### Traces

Un tick qui dépasse son budget (50 ms) laisse une trace, et lui seul ; une par seconde au plus. Le span `tick` porte son numéro (`lbdf.tick`) et la cadence du temps (`lbdf.cadence`) ; dessous, un span par phase, et dans chacune ce qui a duré au moins 1 ms : l'attente d'une tâche de fond et, avec `--profilage`, chaque système.

### Journal

Une ligne qui parle d'une entité donne son numéro dans le champ `numero`. Les unités, les aéronefs, les navires, les trains et les constructions se partagent une seule suite de numéros : chercher `numero = 1234` donne toute la vie de l'un d'eux. Un joueur n'y est jamais nommé par son adresse, mais par un pseudonyme (champ `joueur`) qui change chaque jour et à chaque démarrage.

Pour suivre un domaine de près sans arrêter le monde, écrire un filtre dans le fichier de `LBDF_JOURNAL_FILTRE` : `info,beta1_server::sante=debug`, par exemple. Le serveur le relit toutes les 5 s et le dit au journal. Un fichier vide ou absent rend le filtre du démarrage ; un filtre illisible est signalé, et l'ancien reste.

### Suivre une entité

Pour savoir pourquoi une entité agit comme elle le fait, écrire son numéro dans le fichier de `LBDF_JOURNAL_SUIVI` (100 au plus, séparés par des espaces, des virgules ou des retours à la ligne). Le journal décrit alors l'entité, puis chaque changement, avec le tick : ordre, trajet, cibles, munitions, santé, carburant, passagers pour une unité ; phase de vol et emport pour un aéronef ; avancement et barre de vie pour une construction. Navires et trains se suivent aussi ; les zombies, non : ils n'ont pas de numéro dans cette suite. Vider le fichier arrête le suivi.

## Compilation

Prérequis : Rust, installé par [rustup](https://rustup.rs). La version exacte de la chaîne (avec rustfmt et clippy) est fixée par `rust-toolchain.toml` ; rustup l'installe seul au premier `cargo`. Aucune bibliothèque système n'est nécessaire, seulement un compilateur C pour l'édition de liens (paquet `build-essential` sous Debian ou Ubuntu). La première compilation télécharge beta1-common depuis GitHub, au tag fixé dans `Cargo.toml`.

```
cargo build --release            # binaire : target/release/beta1-server
cargo build --profile rapide     # comme release, sans LTO : plus rapide à compiler, pour itérer
cargo test
cargo fmt --check && cargo clippy --all-targets -- -D warnings
```

Une dizaine d'essais tournent sur de vraies tiles, celles de Brest, publiées avec leur graphe routier dans les [releases de beta1-datachain](https://github.com/labatailledefrance/beta1-datachain/releases) : extraire `essai-brest.tar.zst` dans `../data/generated/`. Sans elles, ils se sautent ; en CI, ils échouent.

La CI vérifie aussi les mods et le déterminisme :

```
target/release/beta1-server --check
target/release/beta1-server --determinism 2000 --threads 1    # même hash…
target/release/beta1-server --determinism 2000 --threads 16   # …qu'ici
```

Banc d'essai : `--profilage` ajoute au bilan des ticks (une ligne du journal par minute : durées et cœurs par phase) le temps de chaque système ; avec `--banc INSTANTANE`, on mesure ainsi une version du code sur l'instantané d'une partie réelle.

Banc de référence : toujours le même combat, dans les vraies rues de Brest (25 tiles, un zombie par habitant). Il demande le jeu d'essai de Brest que publie [`beta1-datachain`](https://github.com/labatailledefrance/beta1-datachain/releases) (`essai-brest.tar.zst`, à extraire dans `../data/generated`) :

```
cargo run --release --example banc -- --threads 4              # durée des ticks, mémoire, ce qui s'est passé
cargo run --release --example banc -- --threads 4 --profilage  # et les systèmes les plus coûteux
cargo run --release --example banc -- --threads 4 --clients 20 # vingt joueurs regardent : ko/s reçus par chacun
cargo run --release --example banc -- --threads 4 --scene lande # toute la lande d'Ouessant brûle
cargo run --release --example banc -- --threads 4 --scene officiel # la partie officielle, un obus par seconde
```

La CI y compare le hash d'état à 1 et 16 threads, puis le chronomètre ; les chiffres de chaque version de `main` sont dans `banc.csv`, `lande.csv` et `officiel.csv`, en release `banc`.

### Parties enregistrées

Avec `--sauvegardes`, le serveur écrit au fil des ticks tout ce qui entre dans la simulation : ordres et votes des joueurs, prévisions météo. Chaque démarrage a son dossier, `ordres/<heure du tick 0>-<tick de départ>/`, avec l'instantané dont la partie est repartie, s'il y en a un. Un joueur n'y est qu'un numéro, sans adresse. Rien ne supprime ces dossiers : le ménage revient à l'opérateur.

La simulation étant déterministe, les mêmes entrées redonnent le même monde :

```
target/release/beta1-server --tiles … --rejeu sauvegardes/ordres/<partie>
```

Le rejeu se fait sans joueur ni attente, avec les mêmes mods et les mêmes tiles. À chaque instantané de la partie, il compare le hash d'état ; au premier écart, il s'arrête, dit à quel tick et sort en erreur. Il donne aussi la durée des ticks (médiane, p99, maximum). Il sert à refaire un défaut vu en partie, à vérifier qu'une réécriture garde le même jeu, et de banc d'essai d'une version à l'autre.

Après une modification des types d'objets des mods, régénérer les schémas avec `cargo run -- --schema schema` (un test vérifie que `schema/` est à jour). L'image se construit avec `docker build .` ; ses images de base viennent de `dhi.io`, qui demande un `docker login dhi.io`.

## Licence

AGPL-3.0-or-later ([LICENSE](LICENSE)). Pour contribuer : [CONTRIBUTING.md](https://github.com/labatailledefrance/.github/blob/main/CONTRIBUTING.md).
