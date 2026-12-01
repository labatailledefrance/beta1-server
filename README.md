# beta1-server

Serveur de simulation de la beta 1 de **La Bataille de France** : Bevy sans rendu, qui fait autorité ; les clients ([beta1-client](https://github.com/labatailledefrance/beta1-client)) affichent et envoient des ordres. Code partagé : [beta1-common](https://github.com/labatailledefrance/beta1-common).

## Lancer

```
cargo run --profile rapide -- --listen 127.0.0.1:7425 --threads 8
cargo run --profile rapide -- --check                          # catalogue et ordre des systèmes, puis sortie
cargo run --release -- --determinism 2000 --threads 1          # hash d'état après 2 000 ticks
cargo run --profile rapide -- --schema schema                  # régénère les JSON Schemas
cargo run --profile rapide -- --mods /chemin --mod base,autre  # autres mods
cargo run --profile rapide -- --tiles /chemin/<publication>    # tiles de la chaîne de données
```

Le dossier des mods vient de `--mods` ou de la variable `MODS` (`/mods` dans l'image, `mods` par défaut). La publication de tiles vient de `--tiles` ou de `TILES` (posée par le chart) ; sans elle, tout est mer : c'est le cas des tests et de la CI. Le scénario se choisit par `--scenario` (`officiel` par défaut). Les prévisions météo viennent de `--meteo` ou de `METEO` (`meteo.bin` écrit par le CronJob `meteo`, relu quand il change, ingéré une fois par minute à tick fixé) ; sans elles, météo calme. Le tick 0 est l'heure réelle du démarrage (A-02) ; les tests et `--determinism` gardent une date fixe.

## Organisation

Ce qui **décrit** le jeu est en données (TOML, dans des mods) ; ce qui le **fait tourner** est en Rust ([E-02](https://github.com/labatailledefrance/documentation/blob/main/OPEN-PROBLEMS.md#e-02--format-des-données), [F-01](https://github.com/labatailledefrance/documentation/blob/main/OPEN-PROBLEMS.md#f-01--moteur), [F-03](https://github.com/labatailledefrance/documentation/blob/main/OPEN-PROBLEMS.md#f-03--modding)).

```
src/
  main.rs          CLI
  app.rs           l'App, les phases et leur ordre : le seul endroit où lire le flux d'un tick
  catalogue/       mods, objets TOML, textes Fluent : validation et compilation
  tiles/           publication, terrain, activation à tick fixé
  zombies/         compteurs des tiles inertes, peuplement des tiles actives, errance, passages de tile
  unites/          unités amies : déploiement, ordres (états désirés), boucle de réconciliation
  aeronefs.rs      aéronefs : vol, poser, carburant, embarquement et débarquement
  vehicules.rs     véhicules terrestres : carburant au mètre, plein, passagers, bruit du moteur
  logistique.rs    dépôts du scénario, demandes et livraisons de ressources
  determinisme.rs  hash d'état
  meteo.rs         horloge (heure UTC des ticks) et météo réelle (A-11)
  reseau.rs        WebSocket, handshake, send queue
mods/base/         le contenu de base, un mod comme les autres
schema/            JSON Schemas des fichiers de mods (générés, versionnés)
```

### Plugins et phases

- **Un plugin Bevy par domaine** : il possède ses composants, ses systèmes et ses messages ; il lit les composants des autres, n'écrit que les siens. Les plugins ne s'appellent pas, ils échangent des messages.
- Un tick avance en `FixedFirst`, puis parcourt les **phases** de `FixedUpdate`, toujours dans cet ordre : `Entrees`, `Tiles`, `Perception`, `Decision`, `Mouvement`, `Combat`, `Logistique`, `Nettoyage`, `Sortie`. Chaque système est rangé dans une phase (`.in_set(Phase::Combat)`).
- **Ambiguïté = erreur** : deux systèmes qui touchent la même donnée sans ordre déclaré (`.chain()`, `.before()`, `.after()`) empêchent le démarrage. `--check` construit tous les schedules et le signale, en nommant les deux systèmes ; la CI le lance.
- Chaque plugin se teste seul : `app::app(catalogue, …)`, puis `app::verifier` et `app::avancer_de` (voir `tests/app.rs`).

### Catalogue et mods

```
mods/<id>/mod.toml                identifiant, version (x.y.z), dépendances
mods/<id>/**/<objet>.toml         un objet par fichier ; l'identifiant est le nom du fichier
mods/<id>/locales/fr/*.ftl        textes (Fluent), clé « <genre>-<identifiant> »
```

- Un fichier d'objet contient une seule table, nommée par le **genre** de l'objet (`[zombie]`). Unités humaines (m, m/s, s, degrés) ; les durées tombent sur un tick (multiple de 0,05 s).
- **Validation stricte** : champ inconnu ou manquant, valeur hors bornes, identifiant invalide, doublon, texte absent, Fluent invalide, fichier inattendu, dépendance absente ou cycle : le serveur refuse de démarrer et liste **toutes** les erreurs.
- **Ordre des mods** : les dépendances d'abord, puis l'ordre déclaré par `--mod`. Un mod chargé plus tard **remplace** un objet de même genre et de même identifiant, et un texte de même clé.
- **Compilation** en une ressource `Catalogue` indexée par entiers (unités de simulation : ticks, cosinus). Les types compilés sont ceux de `beta1-common` (module `catalogue`) : le serveur envoie l'encodage tel quel dans le `Welcome`, le client le décode à l'identique. Son hash BLAKE3 (mods, objets, textes) est la graine du hash d'état ; il sera inscrit dans les instantanés.
- **Pas de rechargement à chaud** : un catalogue changé, c'est un redémarrage, donc un monde remis à zéro.
- **Éditeur** : les fichiers commencent par `#:schema …/schema/objet.schema.json` (Taplo, Even Better TOML) pour l'autocomplétion et les bornes. Après un changement des types, `--schema schema` ; un test vérifie que `schema/` est à jour.

Genres d'objets : `style` (style régional des bâtiments, B-02 : départements couverts, teintes `#rrggbb` des murs et des toits par matériau de la BD TOPO ; table `facade` facultative : largeur des travées, taille des fenêtres, couleurs des volets, parts de volets fermés, vitres brisées, fenêtres murées (1 au plus ensemble), balcons filants ; `defaut` obligatoire, sans département, couvre les autres ; un département dans un seul style ; de l'**affichage** : compilé à part du catalogue (`beta1_common::affichage`), envoyé au `Welcome`, **hors du hash d'état** — changer un style ne remet pas le monde à zéro ; pas de nom affiché, pour la même raison), `itineraire` (classe d'itinéraire de la recherche de chemin), `zombie` (déplacement, perception, alerte, contagion ; valeurs de départ de P-26), `scenario` (état initial : graine, zombies par habitant, type de zombie placé, zones peuplées, tiles actives au démarrage). Une référence vers un autre objet (`type_zombie`) est vérifiée au chargement.

### Tiles

- **Publication** (H-06) : le dossier doit contenir `COMPLET` ; le MANIFESTE donne l'identifiant et les départements. Au démarrage, le serveur lit l'index de chaque paquet et construit un index national tile → (paquet, décalage, taille) : la France entière (790 759 tiles, 4 697 paquets) s'indexe en 11 s sur les disques de srv, 0,2 s quand ils sont en cache. Une tile vue dans deux paquets est refusée. L'**index national** (`index.bin`, livré par la chaîne, empreinte annoncée par le MANIFESTE) donne les drapeaux, la part de bâti et les habitants de chaque tile ; il doit avoir exactement les tiles des paquets.
- **Terrain** : grille de passage de 500 × 500 cases de 2 m (piéton, zombie, bâti, eau ; règles de P-26), occupation du sol, part de bâti. L'empreinte BLAKE3 de la tile est vérifiée. Une tile hors des données est de la mer. L'estran reste à terre tant que les marées ne sont pas simulées (A-11).
- **Activation** : message `ActiverTile` ; lecture et décodage en tâche de fond (`IoTaskPool`), mise en service au tick `demande + DELAI_ACTIVATION` (10 ticks), que le tick attend au besoin. Une tile illisible arrête le serveur plutôt que de simuler un autre monde que celui des données. Les tiles actives sont des entités `TileActive`, rangées par `TileId` dans `TilesActives`.
- Le hash d'état part du hash du catalogue et de l'identifiant de la publication, et couvre les tiles actives.

### Routes

- Le graphe routier de la publication (`graphe.bin`, livré par la chaîne avec l'ordre CCH) se charge **dans un thread à part** au démarrage ; le réseau entre en service au tick 1 200 (60 s), que le tick attend si le chargement n'est pas fini (A-12). Sans publication, pas de réseau.
- Une métrique par **classe d'itinéraire** (genre `itineraire` du catalogue : masse, gabarit, chenillé, vitesse maximale par nature de route ; léger, blindé (à roues), camion, char, piéton). Refus par nature, accès, largeur, hauteur, poids et charge des ponts (B-03) ; sens uniques respectés sur les seules chaussées séparées (A-07).
- Chemin : nœuds par la CCH (crate `cch`, portage de RoutingKit), puis arcs (poids minimal entre deux nœuds consécutifs). Égal à Dijkstra sur 767 chemins de Brest.
- France entière, sur srv : 14,9 M de nœuds, 18 M d'arêtes, 54 M d'arcs CCH ; en service en 60 s ; **9,2 Go au pic** (chart `game` 0.3.0 : 16 Gio au plus).
- **Accroche** d'une position au réseau : index des arêtes par case de 250 m traversée (construit avec le réseau, trié), point le plus proche de l'arête la plus proche praticable par la classe. **Itinéraire routier** de P-26 : les quatre combinaisons d'extrémités des deux arêtes accrochées sont comparées, puis la géométrie est déroulée point par point avec la vitesse permise de chaque tronçon. **Morceaux isolés** : les composantes connexes du réseau (toutes routes, sans orientation) sont calculées au chargement ; si les deux bouts s'accrochent à des morceaux qui ne se rejoignent pas (une piste isolée, un parking : 507 dans le Finistère et la Manche), chacun est réaccroché dans le morceau de l'autre, et l'on garde le plus grand (Utah Beach). Brest : 95 itinéraires à pied sur 100 paires, 0,24 ms chacun.
- **Grille** (`routes/grille.rs`, de P-26) : A\* sur les cases de 2 m des tiles actives (hors d'elles, infranchissable ; coins non coupés, gué cinq fois plus cher), lissé en lignes droites ; case praticable la plus proche à vol d'oiseau.
- **Itinéraire d'une unité** (`routes/itineraire.rs`, fonction pure) : à pied sur la grille sous 2 km ; au-delà, par la route (accroche à 800 m puis 4 km) avec la grille aux deux bouts ; sans route, à pied jusqu'à 3 km. Brest : 602 m à vol d'oiseau, 712 m de marche.
- À venir : coupures par personnalisation partielle (P-09) ; composantes connexes par classe (aujourd'hui toutes classes confondues) ; structure CCH livrée par la chaîne (`cch` sait l'écrire et la relire par `mmap`). L'index d'accroche ajoute quelques secondes et quelques centaines de Mo au chargement de la France : à mesurer sur srv.

### Zombies

- Les zombies d'une tile active sont un composant `Zombies` de l'entité de la tile : une liste et une grille d'occupation (3 zombies au plus par case de 2 m), comme dans P-26. Une entité par zombie coûterait plus cher pour rien.
- **Tiles inertes** : un compteur de zombies par tile de l'index national (`Stocks`, de P-26), au départ habitants × `densite_zombies` du scénario dans les zones peuplées (la métropole ; l'outre-mer est humain, A-10), sauf les tiles `sans_zombie` du scénario (FOB Ouessant, G-06), que le client connaît par le `Depart`. Le hash d'état les couvre par une empreinte d'ensemble tenue à jour à chaque écriture.
- **Peuplement** à la mise en service d'une tile : elle puise dans son compteur, qui tombe à zéro. Placement par hachage (graine, tile, rang, essai), de préférence à 12 m du bâti, toujours sur une case de terre ouverte aux piétons. Identifiants attribués dans l'ordre des tiles.
- **Errance**, en phase Mouvement : décision en parallèle par tile (chaque zombie ne lit que sa tile), application dans l'ordre des tiles puis des zombies, glissement le long des obstacles, passages vers une tile active après tous les déplacements ; une tile inactive fait bord.
- Brest (16 tiles, profil `rapide`) : 48 761 zombies, 1,9 ms par tick, hash compris.
- **Perception** (`zombies/chasse.rs`, de P-26), en phase Perception, en parallèle par tile : chaque zombie regarde à sa période (1 s en errance, 0,25 s en chasse, étalée par identifiant) ; il voit un humain à moins de sa portée (`portee_vue`, 800 m), dans son cône de 120° en errance (tout autour en chasse, ou à moins de 10 m s'il le sent), si le bâti ne coupe pas la ligne de vue ; parmi les quatre plus proches, le premier visible devient son but.
- **Relais** de l'alerte : un chasseur à l'alerte fraîche (3 s) la passe aux voisins à moins de 2,5 m dont l'alerte est plus vieille ; dans la tile seulement, calculé sur l'état d'avant puis appliqué (la plus fraîche l'emporte).
- **Bruit** : chaque tir s'entend jusqu'à la portée du bruit de l'arme (`portee_bruit`, 500 m pour le HK416F, 600 m pour la Minimi, hypothèses de P-26) ; une rafale au même endroit (10 m) fait un seul bruit, entendu pendant une période d'errance (1 s). Un zombie qui ne chasse pas et l'entend, à sa période de perception, est **attiré** : il court vers le tireur pendant la durée d'attirance (30 s, prolongée par chaque nouveau bruit), sans relayer d'alerte ; s'il y voit un humain, il le chasse. Pour le client et le tir, un zombie attiré compte comme en chasse.
- **Poursuite** : à la vitesse de course, en glissant le long des obstacles ; fin de la mémoire de la proie (60 s), ou but atteint sans alerte fraîche : retour à l'errance. Loin du but, le zombie descend un **champ de distance** (`zombies/champs.rs`, P-03, de P-26) : carte des distances à pied sur la grille de 2 m des tiles actives, une pour les buts des chasseurs, une pour ceux des attirés (buts regroupés par carrés de 24 m, accrochés à la case praticable la plus proche), jusqu'à 600 m ; recalculée chaque seconde dans un thread et reprise 0,5 s après son lancement (A-12). Sous 15 m de son but, ou hors du champ, il va droit. Le champ mène au but le plus proche à pied, pas forcément le sien ; il ne couvre pas encore la couronne des tiles actives. Brest : 18 ms par champ, hors de la simulation. À venir : attirance par la fumée, écart individuel dans la foule.
- **Contact** (phase Combat) : un zombie à moins de 1 m mord ; l'unité mordue continue, puis devient zombie après `delai_zombification` (10 s) et se relève en chasse là où elle est tombée (phase Nettoyage).
- **Rayon dégagé** : aucun zombie placé à moins de `rayon_degage` (50 m par défaut) d'un groupe de départ.
- Brest, un zombie par habitant, groupe de huit sans armes : première morsure à 18 s, groupe perdu à 51 s, 52 zombies en chasse au plus ; 2,7 ms par tick (2,6 sans humain).

### Unités

- Une **entité par unité** (elles sont des centaines) : `Unite` (numéro, type, groupe, rang : changements rares), `Mobile` (position, cap, vitesse lissée : à chaque tick), `Ordre`, `Intention`. Types en TOML (genre `unite` : classe d'itinéraire, vitesses de marche et de course) ; le mod `base` a le chef de groupe, le fusilier et le mitrailleur, et seize véhicules (voir *Véhicules terrestres*).
- **Déploiement** : les groupes du scénario (position en Lambert-93 ou UTM, membres dans l'ordre de commandement, D-01) sont posés quand leur tile entre en service, chaque membre sur la case praticable à pied la plus proche (spirale, ordre fixe). La tile d'un groupe est activée au départ avec celles du scénario. Scénario officiel : un groupe de combat de huit à la **FOB Ouessant**, dans le bourg de Lampaul (au départ, le reste de la force d'invasion est au large de la Normandie, G-06), et la tête de pont provisoire d'Utah Beach (trois groupes de véhicules et un groupe de combat) ; tiles d'Ouessant, de Brest et des groupes actives au départ ; la caméra de départ des clients est sur le premier groupe. Les tests jouent un mod d'essai qui remet le groupe dans le quartier Saint-Martin de Brest (posé à 4 m au plus du point donné).
- **But lointain** : un ordre vers un point hors des tiles actives demande ses tiles (le but et ses voisines) ; le calcul de l'itinéraire attend qu'elles soient en service.
- **Ordre = état désiré** (D-02), comme l'objet d'un controller Kubernetes : `Tenir` (sans ordre, l'unité reste où elle est), `Rejoindre` un point, ou `Embarquer` (rejoindre un aéronef posé ou un véhicule, puis monter). À chaque tick, en phase Decision, la réconciliation compare la position à l'ordre et décide de l'intention ; en phase Mouvement, l'intention est appliquée. Une fois le but atteint, l'ordre reste : poussée hors de sa position, l'unité y revient. Un nouvel ordre remplace le précédent.
- **Trajet** : un ordre `Rejoindre` dont le but n'est pas celui du trajet lance le calcul de l'itinéraire dans un thread, sur un instantané (terrains des tiles actives, réseau) ; le résultat est repris **au tick `lancement + 30`** (1,5 s), que la simulation attend au besoin : le monde ne dépend pas de la charge de la machine (A-12). Pendant le calcul, l'unité attend sur place ; sans chemin, elle attend un autre ordre. Elle suit ses pas à sa vitesse de marche, au plus la vitesse permise ; arrivée, elle y reste, et poussée à plus de 2 m elle refait son itinéraire.
- **Ordres des joueurs** (`ClientMessage::Ordre` : 1 à 256 numéros, `Tenir`, `Rejoindre`, `Embarquer` (numéro de l'aéronef ou du véhicule) ou `Debarquer`) : reçus par le réseau, appliqués en phase Entrees au tick qui suit leur arrivée ; numéros inconnus ignorés, le dernier ordre l'emporte (H-03). Plusieurs unités envoyées au même point s'y placent **en formation**, en carré à 3 m d'écart (à l'écart du plus large s'il y a des véhicules, 8 à 18 m), par numéro croissant.
- **Calcul borné** : itinéraires confiés à un pool fixe de 4 ouvriers (le résultat n'en dépend pas), 64 lancements au plus par tick par numéro croissant ; les autres réessaient au tick suivant.
- **Tir** (`unites/combat.rs`, de P-26) : genre `arme` (munition de RESOURCES.md, portée, portée sur les errants, cadence, rafales, pauses, chargeur, rechargement, réaction, probabilité d'abattre `touche_pres · e^(−d / distance_touche) + touche_plancher`, facteur en mouvement) ; `arme` et `dotation` dans le genre `unite`. Le mod `base` a le HK416F (fusilier, chef de groupe, 300 coups) et la Minimi (mitrailleur, 600 coups) : valeurs publiques à vérifier, précision à régler en tests de jeu (D-06).
- L'unité choisit seule sa cible (D-02) : parmi les six zombies les plus proches à portée (un zombie qui erre à moins de 80 m seulement, pour ne pas réveiller la horde), le premier visible. Rafales, pauses, rechargement ; temps de réaction au premier contact après 4 s de silence ; jusqu'à 4 coups par tick. Le hasard est un hachage (graine, unité, tick, coup). Un coup qui abat écrit `Abattu` ; le plugin des zombies le retire (phase Combat : tirs, abattus, contacts, morsures).
- Brest, un zombie par habitant, groupe armé : sans bruit, 8 sur 8 après 300 s, 57 zombies abattus en 301 coups, 3,5 ms par tick ; avec le bruit des tirs, la ville converge : groupe submergé en 110 s après 220 zombies abattus, 5,2 ms par tick ; avec les champs de distance, les zombies contournent le bâti : submergé en 53 s après 136 abattus, 8,1 ms par tick, 5,2 ms une fois la ligne de vue et la pente sans relecture de table à chaque pas (perception 3,9 → 1,4 ms, mouvement 4,0 → 3,0 ms ; le combat ne pèse que 0,15 ms) (2,6 sans armes ; la recherche de cible lit les zombies des seules cases de 50 m à portée). Portées du bruit à régler en tests de jeu.
- **Embarquer** (`Ordre::Embarquer`, consigne `Embarquer` d'un joueur) : chaque unité va à sa place sur un cercle de 8 m autour d'un aéronef **posé** (5 m autour d'un véhicule), puis demande à monter ; un véhicule n'embarque pas. À bord, elle perd son `Mobile` et porte `ABord` : ni vue, ni tir, ni ordre (non commandable), les zombies ne la voient pas ; une unité mordue ne se change en zombie qu'une fois redescendue. Au débarquement, elle retrouve le sol et tient.
- **Activation des tiles** (A-01, premier temps ; désactivation avec la sauvegarde des tiles, A-13) : une fois par seconde, la tile de chaque unité au sol et ses 8 voisines sont demandées ; pas encore de désactivation.
- À venir : décomposition d'un ordre de groupe par le chef (D-01), accusés d'ordres (D-04), réflexes (scores d'utilité), corps, munitions basses.

### Véhicules terrestres

- Un véhicule est une **unité** dont le type a une **motorisation** (`[unite.vehicule]` : places, carburant de RESOURCES.md, réservoir, consommation en L/100 km, débit du plein en L/min, portée du bruit du moteur, écart en formation) : le plugin des unités le déploie (à son écart des autres), lui applique `Tenir` et `Rejoindre` et le déplace ; `vitesse_marche` est sa vitesse hors route, `vitesse_course` sa vitesse maximale sur la route, bornée par sa classe d'itinéraire (`char`, `blinde`, `camion`, `leger`). Le plugin `vehicules` n'écrit que `Carburant` et `Passagers`.
- **Carburant** : consommé au mètre parcouru ; à sec, le véhicule s'arrête et attend le plein **complet** (ou qu'un dépôt n'ait plus rien à lui donner) avant de reprendre son ordre ; à l'arrêt, à portée d'un dépôt, une demande par seconde.
- **Passagers** : comme un aéronef ; l'embarquement exige le véhicule à l'arrêt, `Debarquer` attend l'arrêt, puis les passagers descendent sur son flanc gauche.
- En marche, le moteur s'entend (une fois par seconde) ; un véhicule n'est **pas mordu** (équipage à l'abri ; ni dégâts ni armes de bord pour l'instant).
- Mod `base` : seize véhicules, un par modèle de beta1-assets (Leclerc, Leclerc XLR, VBCI, Griffon VTT, EPC, MEPAC, VOA, Jaguar, VCP, CAESAR, Crotale NG, SAMP/T Mamba, GBC 180, PVP, VT4, VPS ; valeurs à vérifier). Scénario officiel : tous à **Utah Beach** (tête de pont provisoire, en attendant les navires, G-06), avec un groupe de combat et un dépôt de F-34.
- Le modèle 3D de chaque type (`modele = "…"`, unité ou aéronef) va dans l'**affichage**, hors du hash d'état.

### Aéronefs

- Genre `aeronef` (vitesse de croisière en km/h, vitesse verticale, hauteur de croisière, places, carburant de RESOURCES.md, réservoir, consommation en L/h, débit du plein en L/min, portée du bruit du rotor) ; le mod `base` a le **NH90 Caïman TTH**, trois **Tigre** (HAP, HAD antichar, HAD Mistral ; sans armes pour l'instant) et le drone **Spy'Ranger** (batteries ; voilure fixe simplifiée en vol stationnaire), valeurs à vérifier. Le scénario pose des aéronefs (`[[scenario.aeronefs]]`, sur la case libre la plus proche) et des dépôts (`[[scenario.depots]]`, stocks par ressource, rayon) ; officiel : le NH90, les trois Tigre, le Spy'Ranger et un dépôt de F-34 et de batteries sur l'aérodrome d'Ouessant (BD TOPO).
- Une entité par aéronef : `Aeronef` (numéro dans la même suite que les unités, type), `Vol` (position au sol, hauteur, cap, vitesses voulues, phase, case de poser), `Reservoir`, `Soute` (passagers), `OrdreVol`.
- **Ordres** : `Rejoindre` → monter à la hauteur de croisière, voler en ligne droite au-dessus du point, y choisir une **case libre** (carré de 18 m praticable, sans eau ni bâti, à 25 m d'un autre aéronef, à 100 m au plus) puis descendre s'y poser ; l'ordre rempli, il tient. Sans case libre : vol stationnaire. `Tenir` en vol : vol stationnaire. `Debarquer`, posé : les passagers descendent sur son flanc gauche, sur des cases praticables. Il active les tiles autour du point de poser dès qu'il y va, pas celles qu'il survole.
- **Carburant** : consommé en vol, stationnaire compris ; posé à portée d'un dépôt, une demande par seconde (plugin `logistique` : le premier dépôt du scénario à portée qui a la ressource la sert). Réservoir vide en vol : **panne sèche**, descente en autorotation là où il est ; posé sur terre, à sec, il reste au sol jusqu'à ce qu'un dépôt à portée le ravitaille ; en mer, perdu avec ses passagers.
- **Bruit** : en vol, le rotor s'entend une fois par seconde à sa portée ; les zombies y vont, comme pour un tir.
- Ouessant, vraies tiles : posé sur l'aérodrome, vol de 2,4 km jusqu'à Lampaul en 84 s (montée et descente de 25 s), posé à 30 m du point, groupe à bord en 32 s.
- À venir : équipage individuel (pilote, copilote, mécanicien) qui survit à un crash, armement de sabord, patrouilles et waypoints, charge suspendue, météo (plafond, visibilité, vent), maintenance.

## Règles

- **Déterminisme** : même hash d'état quel que soit le nombre de threads ; la CI le vérifie à 1 et 16 threads. Un calcul en tâche de fond rend son résultat à un tick fixé à son lancement.
- **Réseau** : WebSocket sans TLS (l'ingress Traefik porte TLS et les rate limits par adresse IP) ; send queue bornée par client ; message entrant limité à 4 ko. Le `Welcome` donne la caméra de départ (le premier groupe du scénario, à défaut le milieu de ses tiles actives) et le catalogue compilé. Le client envoie sa vue (centre, rayon ≤ 1 km) ; à 10 Hz, la simulation publie l'état et un instantané partagé des zombies, et le thread de chaque client en tire les zombies de sa vue par navigation à l'estime (`reseau/suivi.rs`, de P-26) : il garde ce que le client croit de chaque zombie (numéro court, position, cap, vitesse) et n'envoie que les retraits, les corrections des estimes les plus fausses (tolérance 0,3 m de près, 1,5 m à 1 km) et les poses des nouveaux, les plus proches d'abord, dans 6 ko par état (60 ko/s). 12 000 zombies en mouvement dans 1 km : tous suivis, 2 ko par état en régime. Toutes les 2 s, l'instantané porte aussi la densité des zombies par case de 50 m ; chaque client reçoit celle des tiles à moins de 5 km de sa vue, les plus proches d'abord, dans 12 ko (6 ko/s). Il porte enfin les tiles de toute la France dont le niveau de population n'est plus celui du départ (compteurs modifiés des tiles inertes, tiles actives) : le `Welcome` donne le `Depart` (publication, densité, zones peuplées), le client calcule lui-même la population de départ depuis l'index national, et le thread de chaque client n'envoie que les différences avec ce qu'il croit, les plus proches d'abord, dans 4 ko (`reseau/comptes.rs`, de P-26). Au démarrage, rien ne diffère : rien ne voyage. Avec l'état, chaque client reçoit les **unités** au sol à moins de 5 km de sa vue (type, position, cap, mordue / en marche / tire, but ; carburant et passagers d'un véhicule ; une unité à bord n'est pas envoyée), les **aéronefs** (hauteur, phase du vol, carburant, passagers, point de poser) et les **tirs** récents à moins de 1,5 km (`Unites`) ; les zombies en chasse portent leur état dans l'estime (un changement d'état part tout de suite). Les **ordres** passent par un token bucket par client (5 par seconde, rafale de 20), puis par une file commune de 1 024 ; la simulation en applique 256 au plus par tick ; au-delà, ils sont perdus et comptés. Un message invalide après le handshake coupe la connexion.
- **Image** : construite sur `dhi.io/rust`, exécutée sur `dhi.io/static` (glibc), non root, avec le mod `base` dans `/mods` ; publiée sur ghcr.io avec SBOM et provenance, puis signée (cosign). La signature se vérifie au déploiement (`cosign verify`, voir beta1-helm).

Contribution : [CONTRIBUTING.md](https://github.com/labatailledefrance/.github/blob/main/CONTRIBUTING.md). Licence : AGPL-3.0-or-later.
