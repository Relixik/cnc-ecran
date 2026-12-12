# Manuel d'utilisation — écran CNC (Genmitsu 4040-PRO MAX)

Ce manuel suit l'ordre réel des opérations : la mise en place (une seule fois), puis la
routine pour chaque usinage. Les captures d'écran sont dans `manuel/captures/`.

---

## 1. L'interface en un coup d'œil

**Barre du haut (toujours visible)**

| Élément | Rôle |
|---|---|
| Pastille d'état | Vert *Prêt*, bleu *Usinage*, orange *Pause*, rouge *Alarme*, violet *Déplacement* |
| Titre « repère G54 › » | Un appui ouvre le choix du repère de travail (G54 à G59) |
| **PRISE D'ORIGINE** | Prise d'origine de la machine (`$H`) : les 3 axes vont toucher leurs fins de course |
| **DÉBLOQUER** | Remplace PRISE D'ORIGINE quand la machine est en alarme (`$X`) |
| **PAUSE / REPRISE** | Met en pause ou relance le mouvement en douceur |
| **STOP** | Arrêt complet de l'usinage, sans perdre la position (le grand bouton rouge à bord blanc, en haut à droite) |

**Menu de gauche**

| Page | Sert à |
|---|---|
| **Tableau** | Voir la position, déplacer la fraise, faire les zéros, broche, macros |
| **Palpage** | Trouver automatiquement le dessus de la pièce (zéro Z) avec la plaque |
| **Fichiers** | Choisir le programme G-code à usiner (dossier gcodes, clé USB, historique) |
| **Usinage** | Vue 3D du parcours, lancement, progression, corrections de vitesse |
| **Console** | Envoyer une commande à la main, lire les réponses de GRBL |
| **Surfaçage** | Créer un programme qui aplanit le dessus d'une pièce (bois, plastique) |
| **Machine** | Connexion USB, repère de travail (G54…), prise d'origine, réglages GRBL, mode test, reset, redémarrage du logiciel, extinction du CB1 |

**Le vocabulaire utile**

- **Coordonnées machine** : position absolue de la machine, fixée par la prise d'origine.
  Ne change jamais d'elle-même.
- **Coordonnées pièce** (le gros chiffre sur le Tableau) : position par rapport au **zéro
  que tu définis** sur ta pièce. C'est ce zéro que le programme G-code utilise.
- **Faire le zéro** = dire à la machine « ici, c'est X0 / Y0 / Z0 de ma pièce ».

---

## 2. Mise en place (une seule fois)

### 2.1 Alimentation et branchements

1. **Alimente le CB1 avec une alimentation 5 V 3 A dédiée**, pas avec un chargeur
   de téléphone multiport (c'était la cause des coupures).
2. Branche l'écran en HDMI et son câble USB (pour le tactile).
3. Branche la CNC en USB sur le CB1.
4. Si tu as une caméra, branche-la **après** le démarrage du CB1, ou via un hub USB alimenté.
5. Allume le CB1 : l'écran démarre tout seul et se connecte tout seul à la CNC
   (message « Connecté à /dev/ttyUSB0 »).

> Si l'écran dit « Plusieurs ports USB », va dans **Machine**, choisis le bon port, **CONNECTER**.

### 2.2 Première vérification de la machine (à faire avec moi)

Dans **Console**, appuie sur **$I** puis **$$** : cela affiche la version du firmware et
tous les réglages. Envoie-moi le résultat la première fois, pour vérifier :

- `$22=1` : la prise d'origine est activée (nécessaire pour le bouton PRISE D'ORIGINE) ;
- `$130`, `$131`, `$132` : la course de la machine (environ 400 / 400 / 75 mm) ;
- `$110`… `$112` : les vitesses maximales ;
- `$20` : les limites logicielles. Livrée à `$20=0`, GRBL ne contrôle pas la course des
  commandes saisies ni des macros (l'écran ne contrôle que les jogs et le programme) : la
  page Console l'indique en orange.

**Activer les limites logicielles** (une fois, ensemble) : après une prise d'origine, mesure
la course réelle de chaque axe, règle `$130`, `$131`, `$132` légèrement en dessous
(ex. `$132=74`), puis envoie `$20=1`. Une commande qui sortirait de la course est alors
refusée par GRBL au lieu d'aller taper dans un fin de course.

**Ne modifie pas les réglages `$` sans savoir ce qu'ils font.**

### 2.3 Tester la plaque de palpage

1. Page **Palpage**, branche la pince sur la fraise et pose la plaque.
2. Touche la plaque avec la pince : le voyant **Test du circuit** doit passer à *Contact*.
3. Mesure l'**épaisseur de ta plaque au pied à coulisse** et saisis-la dans
   *Épaisseur de la plaque* (appui sur le champ → pavé numérique → VALIDER).
   La valeur est mémorisée.

Si le voyant ne s'allume pas : ne lance **pas** de palpage, la fraise descendrait dans la plaque.

### 2.4 La broche (molette)

Sur la 4040-PRO MAX, la défonceuse a **son propre interrupteur** et la vitesse se règle à
sa **molette**. L'écran ne l'allume ni ne l'éteint : fais-le à la main, **toujours avant de
lancer l'usinage, après la fin, et avant de toucher la fraise**. STOP arrête les
déplacements, pas la fraise.

Sans relais, le panneau **Défonceuse** n'affiche que l'avance, et le web ne montre pas de
panneau Broche. Si un jour un relais branché sur la sortie broche de la carte commande la
défonceuse, mets `broche_relais = 1` dans `~/.config/cnc-ecran/reglages.txt` sur le CB1,
puis redémarre le logiciel : les boutons MARCHE / ARRÊT et l'état de la broche apparaissent.

---

## 3. Préparer le fichier G-code (sur le PC)

Dans ton logiciel de FAO (Fusion, Carbide Create, Easel, Vectric…) :

1. Post-processeur **GRBL**, unités en **mm**.
2. Note où se trouve **l'origine du programme** (souvent le **coin avant gauche, dessus
   de la pièce**). C'est là que tu feras le zéro sur la machine.
3. Exporte le fichier (`.nc`, `.gcode`, `.ngc`, `.tap`, `.gc` ou `.cnc`).

**Envoyer le fichier sur le CB1** :

1. Ouvre `http://adresse-du-cb1/` dans le navigateur du PC (même réseau).
2. Onglet **Fichiers** → glisse le fichier sur la liste (ou bouton **Envoyer…**).
3. Il apparaît tout seul dans **Fichiers** sur l'écran.

> Un fichier du même nom existe déjà ? La page propose de le remplacer. Le programme
> chargé sur l'écran ne peut être ni remplacé, ni renommé, ni supprimé. Détails de la
> page web : section 8.

---

## 4. Usiner : la routine, étape par étape

### Étape 1 — Prise d'origine

1. Vérifie que rien ne gêne la course de la machine.
2. Appuie sur **PRISE D'ORIGINE** (barre du haut). La machine va en haut, puis au fond.
3. La pastille repasse à **Prêt**.

> À faire **à chaque allumage**. Sans prise d'origine, la machine ne sait pas où elle est.
> L'écran refuse **DÉMARRER**, la reprise à une ligne et **Z EN HAUT** tant qu'elle n'a pas
> été faite depuis la connexion. Après une alarme ou un débranchement USB, refais-la : tes
> zéros pièce sont conservés.
>
> Sur ta 4040-PRO MAX, l'origine est **à l'avant gauche, en haut** (à confirmer avec `$$`).
> Après la prise d'origine, les coordonnées machine sont donc : X et Y à 0, qui **augmentent**
> vers la droite (X+) et vers le fond (Y+) ; Z à 0 en haut, qui devient **négatif** en descendant.
> Pour aller sur ta pièce, tu utilises donc **X+, Y+ et Z−**.

### Étape 2 — Fixer la pièce et la fraise

Bride la pièce bien à plat, monte la fraise, serre la pince.

### Étape 3 — Zéro X et Y (coin de la pièce)

Page **Tableau** :

1. Choisis le **Pas** (ex. 10 mm pour approcher, puis 1, 0.1 pour affiner) et la vitesse.
   - **Réglages XY / Z** : X-Y et Z ont chacun leur pas et leur vitesse (Z va au plus
     à 1000 mm/min). Un appui sur une flèche Z affiche les réglages de Z.
   - Le bouton **…** au bout de la rangée Pas sert à saisir un autre pas (ex. 2.5 mm).
2. Avec les flèches (**X−/X+**, **Y−/Y+**), amène la pointe de la fraise **au-dessus du
   point d'origine** de ton programme (le coin de la pièce, en général).
   - **Pas à pas** : chaque appui avance du pas choisi.
   - **Continu (maintenir)** : la machine bouge tant que tu gardes le doigt appuyé.
   - Utilise **Z+ / Z−** pour descendre près de la pièce et bien viser, puis remonte.
   - Une fois l'origine machine faite, la machine s'arrête au **bout de sa course** au lieu
     d'aller taper la butée : un pas trop grand est raccourci, et un appui vers une butée déjà
     atteinte est refusé. **ALLER À X0 Y0 / Z0** est refusé si le zéro est hors course.
3. Appuie sur **ZÉRO XY**. Les positions X et Y affichent 0.000.

> Le petit bouton **0** à droite de chaque axe fait le zéro d'un seul axe.
> Un appui sur le chiffre permet de **saisir une position** (ex. X = 3 si la fraise
> touche le bord et que son rayon fait 3 mm).

### Étape 4 — Zéro Z avec la plaque de palpage

1. Place la fraise **au-dessus de la pièce**, à 5–10 mm environ du dessus. La page
   **Palpage** affiche Z et a ses propres boutons **Z+ / Z−** (pas 0.1, 1 ou 10 mm).
2. Pose la **plaque sur la pièce**, sous la fraise, et la **pince sur la fraise**.
3. Page **Palpage** : vérifie que le voyant s'allume quand la pince touche la plaque.
4. **LANCER LE PALPAGE Z**. La fraise descend lentement, touche, puis remonte de quelques mm.
5. Message « Palpage réussi » : le **dessus de la pièce est maintenant Z0**. L'encadré
   **Dernier palpage** garde le résultat (Z mesuré, ou la raison d'un échec).
6. **Retire la plaque et la pince.**

> Sans plaque : descends la fraise à la main au pas de 0.1 jusqu'à pincer une feuille de
> papier entre fraise et pièce, puis bouton **0** de l'axe Z.

### Étape 5 — Charger et vérifier le programme

1. **Fichiers** → choisis le fichier (sa ligne est surlignée) → **CHARGER** *nom du fichier*.
   L'écran passe sur **Usinage**. À droite de la liste : un aperçu du parcours, les
   dimensions et la durée du fichier choisi. **Date / Nom** change l'ordre de la liste.
   **SUPPRIMER** (dossier gcodes seulement) efface le fichier choisi après un second appui
   sur **CONFIRMER LA SUPPRESSION** dans les 4 secondes ; le fichier chargé est protégé.
   Les badges signalent le fichier **chargé** et celui **interrompu** (avec sa ligne).
   Onglets : **Dossier gcodes**, **Clé USB** (si une clé est branchée) et **Historique**
   (un usinage interrompu se recharge, la reprise à une ligne propose la ligne enregistrée,
   sauf si le fichier a été modifié entre-temps : choisis alors la ligne toi-même).
2. Regarde la **vue du parcours** :
   - bleu = coupes, pointillés gris = déplacements rapides ;
   - les axes X (rouge) / Y (vert) / Z (bleu) marquent **ton zéro** ;
   - le **cadre gris** = la course de la machine : le dessin doit être **dedans** ;
   - **Dessus / 3D / Face**, glisser du doigt pour pivoter, **+ / −** pour zoomer,
     le bouton cible pour recadrer.
3. Sous le nom du fichier : les dimensions, la profondeur (Z mini) et le nombre de
   lignes. Un appui dessus affiche les bornes détaillées (X, Y, Z mini et maxi). Vérifie
   qu'elles correspondent à ta pièce et que la profondeur est la bonne.
4. Avant de lancer, remonte la fraise de quelques mm au-dessus de la pièce (Z+).

**Facultatif — mode test** : **Machine** → **MODE TEST ($C)**, puis **TESTER** dans
Usinage. GRBL lit tout le fichier **sans bouger** et signale les erreurs ; le test se termine
par « Usinage terminé » et ne s'arrête pas aux changements d'outil. En mode test, l'écran
refuse G10, G28.1 et G30.1 (console, macros, fichier) : GRBL les enregistrerait quand même,
sans avoir bougé, et le zéro serait faux ensuite. Pour en sortir :
**Machine** → **RESET DU CONTRÔLEUR**, puis **CONFIRMER LE RESET** dans les 4 secondes
(le reset est grisé tant que la machine bouge : utilise alors **STOP**).

### Étape 6 — Lancer

1. Lunettes, aspiration, mains hors de la zone.
2. Allume la **défonceuse** à son interrupteur et règle sa vitesse à la molette.
3. **Usinage** → **DÉMARRER**.
4. Suis la progression : la partie **rouge** est usinée, le point blanc et rouge est la fraise,
   avec le temps écoulé et le temps restant estimé.

**Pendant l'usinage** :

| Besoin | Action |
|---|---|
| Ralentir / accélérer la coupe | **Corrections → Avance** : −10, −1, 100, +1, +10 (%) |
| Ralentir les déplacements rapides | **Vitesse rapide** : 25 %, 50 %, 100 % |
| Pause (vérifier, souffler les copeaux) | **PAUSE**, puis **REPRISE** (en haut, ou le gros bouton de la page Usinage) |
| Problème | **STOP** — la machine freine puis s'arrête, la position est conservée |

> En cas de danger immédiat (choc, pièce qui bouge) : **bouton d'arrêt d'urgence de la
> machine** ou **coupure de l'alimentation de la CNC**. L'écran n'est pas un arrêt d'urgence.

### Étape 7 — Changement d'outil (si le programme en contient, M6)

1. L'usinage se met en attente et un bandeau orange s'affiche. **La défonceuse tourne
   toujours** : coupe-la à son interrupteur avant de toucher la fraise.
2. **Tableau** → **Z EN HAUT**, change la fraise.
3. **Palpage** → refais le **zéro Z** avec la plaque (la nouvelle fraise n'a pas la même longueur).
   **Ne refais pas le zéro X/Y.** Avec l'autonivelage actif, pose la plaque n'importe où
   au-dessus de la zone gravée : l'écran tient compte de la carte (voir section 9).
4. Retire la plaque, **rallume la défonceuse**, puis **Usinage** → **REPRENDRE** →
   **CONFIRMER** (second appui : il confirme que la fraise tourne ; sur le PC, une question
   le demande). L'écran remonte d'abord Z en haut de la course (sans prise d'origine : au
   plus haut du programme, et jamais plus bas que la fraise au moment du M6), revient en X/Y là où le programme avait laissé la fraise (tu
   as pu déplacer la machine pendant le changement), puis remet l'état du programme (G0/G1,
   avance, G90…) que le palpage a modifié : le premier déplacement ne frôle pas les brides.

> Si la nouvelle fraise est bien plus longue, son zéro Z peut faire sortir le programme de la
> course : l'avertissement orange réapparaît et **REPRENDRE** est refusé.
>
> Pendant le changement d'outil, l'écran refuse la prise d'origine, les zéros X/Y, le
> changement de repère (G54 à G59) et les commandes `$` : ils décaleraient la suite de
> l'usinage.

### Étape 8 — Fin

1. Le message « Usinage terminé » s'affiche.
2. Éteins la broche si elle tourne encore.
3. **Tableau** → **Z EN HAUT**, puis dégage la pièce.

---

## 5. Les boutons du Tableau, en détail

| Bouton | Commande | Effet |
|---|---|---|
| ZÉRO XY | `G10 L20 P0 X0 Y0` | Position actuelle = X0 Y0 de la pièce |
| ZÉRO XYZ | `G10 L20 P0 X0 Y0 Z0` | Idem pour les 3 axes |
| ALLER À X0 Y0 | `G90 G0 X0 Y0` | Revient au-dessus du zéro pièce (**remonte Z avant !**). Après la prise d'origine seulement : à la mise sous tension, GRBL reprend le zéro de la dernière fois depuis un point quelconque |
| ALLER À Z0 | `G90 G0 Z0` | Descend jusqu'au dessus de la pièce (Z0) : pratique pour vérifier le zéro. Après la prise d'origine seulement |
| Z EN HAUT | `G21 G53 G0 Z…` | Remonte Z en haut de la course, sous le contact d'origine (après la prise d'origine seulement). Carte GRBL standard : `Z-1` (le dégagement `$27`, 1 mm au moins), car `G53 G0 Z0` presserait à nouveau le contact. Origine forcée à 0 (option `Z` de `$I`) : `Z0`, le contact est déjà au-dessus |
| PRISE D'ORIGINE Z (page Machine) | `$HZ` | Prise d'origine de Z seul. Le bouton n'apparaît que si le firmware la propose (option `H` de `$I`) : GRBL 1.1h d'origine ne l'a pas et resterait bloqué |
| MARCHE / ARRÊT | `M3` / `M5` | Broche, avec un relais seulement (`broche_relais = 1`, voir 2.4) |

---

## 6. En cas de problème

| Message / situation | Que faire |
|---|---|
| Pastille **Alarme** | Lire le message en haut. Souvent : fin de course touché ou arrêt brutal. Après un fin de course (alarme 1 ou 2), GRBL ne répond plus : **Machine → RESET DU CONTRÔLEUR** d'abord. Puis **DÉBLOQUER** et **PRISE D'ORIGINE**. |
| **Erreur 15** : hors des limites | Le mouvement sortirait de la course. Le plus souvent : zéro fait trop près d'un bord (ex. Z0 tout en haut alors que le programme remonte à Z+5). Vérifie que le dessin est dans le cadre gris de la vue 3D. |
| Avertissement orange « Prise d'origine pas faite » | **PRISE D'ORIGINE** (barre du haut). Tes zéros pièce sont conservés. |
| Avertissement orange « Repère : le programme passe en G54… » | Le fichier choisit un autre repère que celui de l'écran. Choisis ce repère (titre « repère G5x › ») et fais-y tes zéros, ou retire la ligne G54…G59 du fichier en FAO. |
| Avertissement orange « ligne … : G53 / G28 … hors de la course machine » | Le fichier va en cotes machine sur un contact d'origine (souvent `G28` ou `G53 G0 Z0` en fin de programme). Retire la ligne en FAO, ou remplace-la par `G53 G0 Z-1`. |
| Avertissement orange « Course machine pas encore lue » | Attends quelques secondes après la connexion ; si ça reste : **Machine → ACTUALISER → CONNECTER**. |
| « GRBL ne répond plus » | La carte ne répond plus alors que l'USB est branché : vérifie son alimentation. L'écran se reconnecte seul ; refais la prise d'origine. |
| « Ligne N du fichier trop longue pour GRBL » | Une ligne dépasse 79 caractères utiles : régénère le fichier en FAO (moins de décimales). |
| « Ligne N du fichier : commande $ … interdite » | Le fichier contient une commande GRBL (`$H`, `$X`…), souvent ajoutée par le post-processeur. Retire-la (ou change de post-processeur) et fais la prise d'origine depuis l'écran. |
| « Ligne N du fichier : G92 (ou G10, G43.1) déplace l'origine pièce » | Le fichier refait ses zéros en cours de route : le contrôle de course ne peut pas le suivre. Retire la ligne en FAO et fais les zéros depuis l'écran. |
| « G92 et G43.1 sont refusés » (console, macro) | GRBL efface ces décalages à chaque redémarrage (STOP, reconnexion) sans prévenir : l'usinage suivant partirait d'un autre zéro. Un `G49`, que beaucoup de post-processeurs écrivent en tête de fichier, annulerait aussi `G43.1` sans que le contrôle de course le voie. Fais tes zéros avec **ZÉRO XY** / **ZÉRO XYZ** (`G10 L20`, gardé en mémoire), et le zéro Z de chaque outil avec **ZÉRO Z** ou **PALPER Z**. |
| « Prise d'origine désactivée ($22=0) » | Z EN HAUT, `G53`, `G28` et `G30` demandent la prise d'origine, dans la console comme dans un programme. Active-la (console : `$22=1`), puis **PRISE D'ORIGINE**. |
| Avertissement orange « Unités : GRBL est resté en pouces » ou « Mode relatif » | Le programme précédent (pouces) ou une ligne tapée en console a laissé GRBL en `G20` ou `G91`, et le fichier ne choisit pas son mode avant de bouger. Tape `G21` (ou `G90`) dans la console, ou ajoute-le en tête du fichier. |
| « $23 changé (ou $3, $100…, $130…) : refais la prise d'origine » | Le côté d'origine, le sens d'un axe, les pas par mm ou la course ont changé : la position machine ne correspond plus. **PRISE D'ORIGINE**. |
| « Reprise impossible : depuis ce zéro Z, le programme sort de la course » (changement d'outil) | Le nouvel outil est plus long : avec ce zéro Z, le programme monterait au-dessus du haut de la machine. Refais le zéro Z sur la pièce (**ZÉRO Z** ou **PALPER Z**), ou sors moins l'outil de la pince. |
| « Zéro ou commande tout juste envoyé : relance dans un instant » | Le contrôle de course attend le rapport de GRBL avec le nouveau zéro (moins d'une seconde). Rappuie sur **LANCER**. |
| « Ligne N du fichier : changement d'outil (M6) dans un programme en relatif (G91) » | Après un changement d'outil, l'écran repart du point du programme, qu'il ne peut pas retrouver dans un programme en relatif. Régénère le fichier en absolu (G90) en FAO. |
| « Reprise impossible … se dégage en cotes machine » | Sans prise d'origine, l'écran ne sait pas à quelle hauteur le programme passait au-dessus des brides (`G53`, `G28`, `G30`). Active la prise d'origine (`$22=1`) et fais-la avant de reprendre. |
| « Palpage : aucun contact » | La plaque n'a pas été touchée : la pince était-elle branchée ? Descente maximale trop courte ? |
| « Fraise hors de la carte de hauteurs » | Une carte d'autonivelage existe : le zéro Z et le palpage se font au-dessus du PCB. Sinon, **EFFACER LA CARTE** (Palpage › Autonivelage PCB). |
| « Carte faite avec une autre origine X/Y » | Le zéro X/Y a bougé depuis la grille : refais la grille. |
| « Carte d'autonivelage effacée : au redémarrage de GRBL, le zéro Z a bougé » | Un G92 ou G43.1 tapé avant la grille a été perdu au redémarrage (STOP, RESET, reconnexion) : refais le zéro Z puis la grille. |
| « Autonivelage impossible, ligne N … arc (G2/G3) » | Le programme contient des arcs : exporte-le en lignes droites (FlatCAM le fait par défaut). |
| L'écran ne se connecte pas | Câble USB de la CNC ; **Machine → ACTUALISER → CONNECTER**. |
| Le dessin sort du cadre gris | Mauvais zéro, ou origine du programme différente de celle prévue en FAO. |
| Le CB1 s'éteint tout seul | Alimentation : utiliser une alimentation 5 V 3 A dédiée. |
| L'écran ne répond plus normalement | **Machine → REDÉMARRER LE LOGICIEL**, puis **CONFIRMER** : le logiciel se relance en quelques secondes. |

**Console** : **$$** = réglages, **$#** = zéros mémorisés, **$G** = modes actifs,
**$I** = version. **SAISIR G-CODE** permet de taper n'importe quelle commande.
**MASQUER OK** cache les réponses « ok » de GRBL pour mieux lire le reste.

**Réglages GRBL** : **Machine → RÉGLAGES GRBL ($$)** affiche les réglages du contrôleur
avec leur signification (lecture seule ; **RELIRE** les redemande à GRBL).

**Macros** : **Tableau → MACROS…** (colonne « Aller à »). Elles se modifient depuis la
page web (panneau Macros → **Modifier les macros…**) ou dans
`~/.config/cnc-ecran/macros.txt` sur le CB1, une par ligne : `Nom | commande ; commande`.
Exemple fourni : *Au-dessus du zéro*. Six macros au plus. Les macros ne sont pas
contrôlées par rapport à la course : n'y mets pas `G53 G0 X0 Y0` ni `G28`, qui vont sur
les contacts d'origine avec une carte GRBL standard. Commence une macro qui bouge par
`G21 G90` : après un programme en pouces ou un `G91` tapé en console, GRBL reste en pouces
ou en relatif (pendant un changement d'outil, l'écran les remet déjà).

---

## 7. Aide-mémoire (à imprimer)

1. Allumer → **PRISE D'ORIGINE**
2. Brider la pièce, monter la fraise
3. **Tableau** : amener au coin → **ZÉRO XY**
4. **Palpage** : plaque + pince → **LANCER** → retirer plaque et pince
5. **Fichiers** → **CHARGER** → vérifier la vue 3D (dans le cadre, bonne profondeur)
6. Broche ON → **DÉMARRER**
7. Fin → broche OFF → **Z EN HAUT**
8. Pour ranger : **Machine → ÉTEINDRE LE CB1** → **CONFIRMER**, attendre l'écran noir, puis couper le courant

---

## 8. Depuis le PC : la page web

Ouvre `http://adresse-du-cb1/` dans le navigateur du PC (même réseau). Rien à installer.

- **Fichiers** : glisse tes fichiers G-code sur la liste pour les envoyer. Dossiers,
  renommer, supprimer, télécharger, trier par date, nom, taille, dimensions ou durée
  (la flèche inverse l'ordre), champ **Rechercher…** pour filtrer par nom.
  **Aperçu** montre le parcours en 3D ; **Charger** le prépare sur l'écran, comme
  depuis l'onglet Fichiers de l'écran. L'onglet **Clé USB** apparaît quand une clé est
  branchée sur le CB1 (lecture seule : **Copier dans gcodes**).
- **Suivi** : état, voyants X Y Z (fins de course), P (sonde) et D (porte) à côté de
  l'état, positions, progression, temps restant, vue 3D avec la fraise, le zéro, une
  grille de 10 mm et la course de la machine en pointillés, console et caméra.
  Le nom du programme chargé est en titre du panneau Usinage ; survole ses dimensions
  pour voir les bornes X, Y, Z. Un bouton grisé explique pourquoi quand on le survole.
- **Panneaux repliables** : Palpage Z, Autonivelage PCB, Surfaçage, Broche, Macros, Machine et Caméra se replient
  d'un clic sur leur titre ; le navigateur s'en souvient.
- **Pilotage** : tout ce que fait l'écran (déplacements, zéros, palpage, origine,
  broche, macros, lancement, reprise à une ligne, corrections, saisie G-code).
  Au clavier, souris posée sur le pavé de déplacement : flèches pour X et Y, Page↑ /
  Page↓ pour Z. Ailleurs dans la page, ces touches font seulement défiler.
  Partout dans la page : **Espace** = pause / reprise, **Échap** = STOP (pendant un
  usinage ou un déplacement ; sinon Échap ferme seulement un menu ouvert). Un
  déplacement au pavé ne se met pas en pause : PAUSE ou Espace l'arrête.
- **Macros** : **Modifier les macros…** ouvre l'éditeur (nom, puis les commandes
  séparées par « ; », sans accent ni `! ~ ?`). **Enregistrer** les met à jour sur
  l'écran aussi.
- **Console** : **Masquer ok**, **Défilement auto** et **Effacer** (efface la page
  seulement). Dans le champ G-code, **↑ / ↓** rappellent les commandes précédentes.
- **Historique** : chaque usinage avec sa durée et sa fin. Un usinage interrompu peut
  être rechargé et repris à la ligne enregistrée.

Qui a la main ? Les deux, comme Mainsail et KlipperScreen pour une imprimante 3D.
C'est l'état de la machine qui décide : pendant un usinage, seuls PAUSE, REPRISE, STOP
et les corrections sont acceptés, d'où qu'ils viennent. Chaque action venue du PC
s'affiche sur l'écran (« Depuis le PC : … ») pour la personne devant la machine.
L'écran verrouillé ne bloque pas le PC.

Sécurité : en déplacement continu depuis le PC, si le navigateur se ferme ou perd le
Wi-Fi, la machine s'arrête en moins d'une seconde.

---

## 9. Autonivelage des PCB

Une plaque de circuit imprimé n'est jamais parfaitement plane : un voile de 0,1 mm suffit
pour que l'isolation (0,1 mm de profondeur) coupe trop profond d'un côté et pas du tout de
l'autre. L'autonivelage mesure la surface du cuivre sur une grille de points, puis corrige
le Z du programme pendant l'usinage. **Réservé au PCB** : la fraise touche le cuivre
directement, sans plaque. Pour le bois ou le plastique, on surface la pièce à la place.

### Préparer

1. PCB bridé à plat, programme d'isolation chargé (**Fichiers → CHARGER**).
2. **PRISE D'ORIGINE**, **ZÉRO XY** au coin du PCB, puis **zéro Z approximatif** à la plaque
   comme d'habitude.
3. Pince sur le **cuivre** du PCB, **hors du rectangle de la zone affichée** : entre deux
   points, la fraise passe à 1 mm au-dessus du cuivre et arracherait une pince posée dedans.
   Page **Palpage → AUTONIVELAGE PCB ›** : le voyant **CONTACT** doit s'allumer quand tu
   touches le cuivre avec la fraise.

### Palper la grille

1. Règle le **pas de la grille** (5 mm par défaut, de 3 à 10) et la **marge** autour de la
   zone de coupe (0,5 mm). L'écran affiche la zone, le nombre de points et la durée.
2. **PALPER LA GRILLE**, main près de l'arrêt d'urgence. La machine :
   - monte à Z5 au moins (ou reste plus haut), va au-dessus du premier point (coin avant
     gauche de la zone), y **descend en palpant** jusqu'au cuivre et refait le **zéro Z sur
     le cuivre**. Le trajet se fait à Z5 de l'ancien zéro : vérifie qu'aucune bride ne
     dépasse cette hauteur. Fraise à moins de 5 mm du haut de la course : la grille est
     refusée, descends-la d'abord ;
   - palpe chaque point deux fois (rapide puis lent), en serpentin ;
   - remonte à Z5 à la fin.
3. Message « Carte prête » : la carte affiche ses hauteurs et l'écart. Au-delà de
   **0,15 mm**, elle est en orange : vérifie que le PCB est bien bridé.
4. **AUTONIVELAGE INACTIF** → appuie : il passe à **AUTONIVELAGE ACTIF** (vert). La page
   Usinage le rappelle en vert sous le nom du programme.
5. Retire la pince, puis **DÉMARRER** comme d'habitude.

Ce que fait la correction : chaque point du programme **sous Z1** est monté ou descendu de
la hauteur du cuivre à cet endroit, et les longues lignes sont découpées là où la surface
n'est pas plane. Les déplacements au-dessus de Z1 (les `G0 Z2` entre deux coupes) ne
changent pas. Avec une carte plate, le programme envoyé est identique au fichier.

La carte reste valable pour **tous les programmes de la même plaque** (isolation, perçage,
détourage) tant que tu ne refais pas le zéro X/Y. Elle est gardée à l'extinction ; on la
réactive à la main après un redémarrage.

### Changement d'outil

Ne refais **pas** la grille : **Palpage** → plaque posée **au-dessus de la zone gravée**
(la zone palpée par la grille) → **LANCER LE PALPAGE Z**. L'écran règle le zéro en tenant
compte de la hauteur du cuivre sous la plaque, et l'affiche dans le message. Même chose pour
**ZÉRO Z** au Tableau, et pour **ZÉRO XYZ** fait en X0 Y0. Hors de cette zone, ces boutons
sont refusés tant qu'une carte existe. En console et dans les
macros, un zéro Z tapé à la main (G10 avec Z, G92.1) est refusé tant que la carte est
valable : il ne tiendrait pas compte de la carte. `G92` et `G43.1` sont toujours refusés.

### Contrôle de planéité

**CONTRÔLE DE PLANÉITÉ** palpe les 4 coins et le centre de la zone, sans changer ni le
zéro ni la carte, et affiche la hauteur de chaque point par rapport au premier. Utile pour
vérifier le bridage avant de lancer une grille.

### Limites

- Pas d'arcs (G2/G3) dans le programme, ni de G92, G53, G28 ou palpage : l'écran refuse
  de lancer et donne la ligne.
- Un STOP, une alarme ou une coupure pendant la grille : pas de carte, et le zéro Z a pu
  changer. Refais-le avant d'usiner.
- Hors de la zone palpée, l'écran utilise la hauteur du bord le plus proche et le signale
  au lancement.

---

## 10. Surfaçage

Pour le bois ou le plastique, on ne corrige pas le programme : on **rend la pièce plane**.
Surface une face, retourne la pièce, surface l'autre : les deux faces sont alors
parallèles et le zéro Z fait à la plaque est juste partout.

### Créer le programme

1. Page **Surfaçage** (ou panneau **Surfaçage** de la page web).
2. Règle la zone (**longueur X**, **largeur Y**), le **diamètre de la fraise** (fraise à
   surfacer de 22 mm par défaut), le **recouvrement** entre deux rangées (40 %), la
   **profondeur totale** à enlever, la **profondeur par passe** et l'**avance**.
   La ligne de résumé donne le nombre de rangées, de passes et la durée.
3. **CRÉER ET CHARGER LE PROGRAMME** : le fichier `surfacage-Lxl.nc` est écrit dans le
   dossier gcodes et chargé. La page Usinage le montre en 3D.

### Usiner

1. **PRISE D'ORIGINE**, pièce bridée **sans bride dans la zone ni à moins d'un rayon de
   fraise + 1 mm des bords en X** : la fraise plonge hors de la pièce, à gauche.
2. **ZÉRO XY** au coin avant gauche de la zone.
3. **Zéro Z sur le point le plus haut** de la pièce (plaque de palpage) : la fraise
   n'enlève jamais plus d'une profondeur de passe à la fois.
4. Allume la défonceuse si elle a son propre interrupteur, puis **DÉMARRER**, main près
   de l'arrêt d'urgence. La fraise fait des allers-retours en X, rangée après rangée, et
   recommence une passe plus bas jusqu'à la profondeur totale.

S'il reste des zones non surfacées, refais le zéro Z sur la surface déjà usinée et relance
le programme : il enlève la profondeur totale une nouvelle fois.
