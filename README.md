# cnc-ecran

Interface tactile (HDMI 7" 1024x600) pour piloter la Genmitsu 4040-PRO MAX (GRBL)
depuis un BigTreeTech CB1. Rust + Slint, dessin direct DRM/KMS sans serveur X,
tactile via libinput.

## Développer sur le PC

    cargo run

La fenêtre s'ouvre en 1024x600 et se connecte toute seule au **simulateur GRBL**
si aucune machine n'est branchée. Les G-code sont lus dans `gcodes/`.

    cargo test

## Installer sur le CB1

    powershell -File deploy\deployer.ps1

Compile en aarch64 dans Docker (Debian 12, comme la carte), copie le binaire dans
`/home/cnc/cnc-ecran/` et (re)démarre le service `cnc-ecran`.

Sur le CB1 : fichiers G-code dans `~/gcodes` (et clés USB sous `/media`).
Port série détecté automatiquement (`/dev/ttyUSB*`, `/dev/ttyACM*`, 115200 bauds) ;
`CNC_PORT=/dev/ttyUSB0` pour forcer, `CNC_GCODE_DIR=...` pour un autre dossier.

**Attention :** CNCjs tourne aussi sur le CB1. Un port série ne peut être ouvert
que par un seul programme : l'écran ou CNCjs, pas les deux en même temps.

## Organisation

- `src/grbl.rs` : analyse du protocole GRBL 1.1 (états, alarmes, erreurs en français)
- `src/link.rs` : thread de liaison série, envoi par comptage de caractères, arrêt sûr
- `src/sim.rs`  : simulateur GRBL pour développer sans machine
- `src/main.rs` : branchement interface ↔ liaison
- `ui/main.slint` : interface

## Sécurité

- STOP = pause (`!`) puis reset uniquement une fois la machine immobile
  (un reset en mouvement fait perdre la position, alarme 3).
- Toute erreur GRBL pendant un usinage arrête l'usinage.
- Jog continu : distance limitée à 8 s de mouvement si le relâchement du doigt
  n'est pas reçu ; relâcher envoie l'annulation de jog (0x85).
