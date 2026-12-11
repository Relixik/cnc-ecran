# cnc-ecran

Interface tactile (HDMI 7" 1024x600) pour piloter la Genmitsu 4040-PRO MAX (GRBL)
depuis un BigTreeTech CB1. Rust + Slint, dessin direct DRM/KMS sans serveur X,
tactile via libinput.

## Développer sur le PC

    cargo run

La fenêtre s'ouvre en 1024x600 et se connecte toute seule au **simulateur GRBL**
si aucune machine n'est branchée. Les G-code sont lus dans `gcodes/`.

    cargo test

Une fois par clone, activer le hook de messages de commit :

    git config core.hooksPath .githooks

Manuel utilisateur : `manuel/MANUEL.md`.

## Installer sur le CB1

    powershell -File deploy\deployer.ps1

Compile en aarch64 dans Docker (Debian 12, comme la carte), copie le binaire dans
`/home/cnc/cnc-ecran/` et (re)démarre le service `cnc-ecran`.

Sur le CB1 : fichiers G-code dans `~/gcodes` (et clés USB sous `/media`).
Port série détecté automatiquement (`/dev/ttyUSB*`, `/dev/ttyACM*`, 115200 bauds) ;
`CNC_PORT=/dev/ttyUSB0` pour forcer, `CNC_GCODE_DIR=...` pour un autre dossier.

## Interface web

Le programme de l'écran sert aussi une page web, sans rien installer d'autre :

- sur le CB1 : `http://adresse-du-cb1/` (port 80) ;
- sur le PC : `http://localhost:8000/` pendant `cargo run` ;
- `CNC_WEB_PORT=...` pour un autre port. Port occupé : l'écran démarre quand même et l'indique.

Fichiers (envoi par glisser-déposer, dossiers, tri, aperçu 3D, clé USB en lecture
seule), suivi en direct, caméra (`ustreamer`, port 8080), pilotage complet et
historique des usinages. Pas de mot de passe : réservé au réseau local.

L'écran et la page pilotent la même connexion GRBL avec les mêmes garde-fous
(`src/actions.rs`) : c'est l'état de la machine qui décide, PAUSE et STOP sont
toujours acceptés. Une action venue du PC s'affiche sur l'écran (« Depuis le PC : … »).

### Retrait de CNCjs

`deploy\deployer.ps1` arrête et désactive le service `cncjs` (il bloquerait le port
série). Une fois la page web validée, le supprimer à la main sur le CB1 :

    sudo systemctl disable --now cncjs
    sudo npm uninstall -g cncjs
    sudo apt remove nodejs

## Organisation

- `src/machine/` : la machine
  - `grbl.rs` : analyse du protocole GRBL 1.1 (états, alarmes, erreurs en français)
  - `link.rs` : thread de liaison série, envoi par comptage de caractères, arrêt sûr
  - `sim.rs` : simulateur GRBL pour développer sans machine
- `src/job/` : les programmes G-code
  - `gcode.rs`, `toolpath.rs` : lecture du G-code, parcours et rendu
  - `files.rs` : dossiers G-code vus du web ; aperçu, dimensions et durées calculés par le navigateur
    (`web/gcode.js`)
  - `history.rs` : historique des usinages (`historique.csv`) ; `resume.rs` : reprise à une ligne
- `src/leveling/` : carte de hauteurs et correction du programme (autonivelage PCB)
- `src/web/` : serveur HTTP (tiny_http), SSE, routes ; page dans `web/`
- `src/app/` : l'application de l'écran
  - `mod.rs` : état (`App`) ; `callbacks.rs` : rappels de l'interface, une fonction par page
  - `events.rs` : boucle d'événements GRBL (liaison, demandes du web, avancement, connexion automatique)
  - `perform.rs` : `perform()` exécute toutes les actions, de l'écran comme du web
  - `job.rs`, `file_list.rs`, `path_view.rs`, `publish.rs`, `settings_view.rs`, `autolevel.rs` : programme chargé,
    page Fichiers, vue du parcours, état publié, réglages, pilotage de l'autonivelage
- `src/main.rs` : démarrage et `--bench`
- `src/actions/` : actions et garde-fous communs à l'écran et au web
- `src/shared.rs` : état publié pour le web ; `src/settings.rs` : réglages ; `src/surfacing.rs` : surfaçage
- `src/testutil/` : données communes aux tests
- `ui/` : interface Slint
  - `main.slint` : fenêtre, barres de navigation et du haut, fenêtres superposées (pavé, macros, repère…)
  - `pages/` : une page par fichier ; chaque page déclare les propriétés et rappels qu'elle utilise, liés à
    la fenêtre dans `main.slint`
  - `widgets.slint`, `theme.slint`, `types.slint`, `icons.slint` : composants, palette, structures, icônes

## Sécurité

- STOP = pause (`!`) puis reset uniquement une fois la machine immobile
  (un reset en mouvement fait perdre la position, alarme 3).
- Toute erreur GRBL pendant un usinage arrête l'usinage.
- Jog continu : distance limitée à 8 s de mouvement si le relâchement du doigt
  n'est pas reçu ; relâcher envoie l'annulation de jog (0x85).
- Jog continu depuis le web : le navigateur le renouvelle toutes les 250 ms ; sans
  nouvelle pendant 500 ms (onglet fermé, Wi-Fi coupé), l'annulation est envoyée.
