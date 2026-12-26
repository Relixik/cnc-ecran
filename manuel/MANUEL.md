# Manuel d'utilisation — CNC Genmitsu 4040-PRO MAX et son écran

Ce manuel a trois parties :

- **Partie 1 — Les écrans** : ce que chaque page affiche, ce que chaque bouton fait et ce que tu
  peux régler.
- **Partie 2 — Utiliser la CNC** : la mise en place (une seule fois), le zéro de la pièce et le
  palpage, puis un usinage complet, avec ou sans changement de fraise.
- **Partie 3 — En cas de problème** : les messages de l'écran et ce qu'il faut faire, puis un
  aide-mémoire à imprimer.

Les noms de boutons sont écrits **comme à l'écran**. Le PDF illustré se construit à partir de ce
fichier avec `python -I manuel/construire.py manuel`, puis Edge (commande en tête de `construire.py`).

> **Sécurité, à lire une fois pour toutes.** L'écran n'est pas un arrêt d'urgence. La
> défonceuse a son propre interrupteur : **STOP arrête les déplacements, pas la fraise**. En cas
> de danger (choc, pièce qui bouge, fumée), utilise le **bouton d'arrêt d'urgence de la machine**
> ou coupe son alimentation, puis la défonceuse.

---

# Partie 1 — Les écrans

## 1.1 Ce qui est commun à toutes les pages

![La page Tableau, celle que tu utilises le plus.](img/01-tableau.png)
<!-- repères: 14,72 200,22 774,12 906,12 354,76 200,150 356,138 114,343 520,151 520,215 621,391 735,303 826,383 380,431 -->

1. **Menu** : Tableau, Palpage, Surfaçage, Fichiers, Usinage, Console, Machine. La page ouverte est en blanc.
2. **Bande d'état** : toute la bande prend la couleur de l'état. Dessous : le repère de travail et le port.
3. **Pause** : arrêt en douceur ; devient **Reprise** (vert).
4. **STOP** : arrêt de l'usinage, toujours visible. La position est conservée.
5. **G54** : choix du repère de travail.
6. **Position pièce** (gros chiffres) et, en petit, la position **machine**.
7. Bouton **0** : zéro de cet axe seul.
8. **Zéro XY / Zéro XYZ**.
9. **Réglages XY / Z** et le mode **Pas à pas** / **Continu (maintenir)**.
10. **Pas** et **Vitesse** du déplacement.
11. **Croix de déplacement** X / Y avec diagonales ; **Annuler** au centre.
12. **Z+ / Z−**.
13. **Macros…**, **Z en haut**, **Aller à X0 Y0**, **Aller à Z0**.
14. Panneau **Défonceuse**.

### La barre du haut

Elle est toujours visible, quelle que soit la page.

| Élément | Rôle |
|---|---|
| **Bande d'état** (à gauche) | Le nom de l'état en grand, sur la couleur de l'état (tableau ci-dessous). En dessous : le repère de travail et le port (« Repère G54 · /dev/ttyUSB0 ») |
| **Message** | À côté de l'état : la dernière information ou le dernier refus (bordure rouge pour une erreur). Le texte coupé (« … ») est lisible en entier dans **Console** |
| **Case de commande** | N'apparaît que quand elle sert : **Déverrouiller** en alarme, **Reprendre** au changement d'outil, **Verrouiller** / **Libérer l'écran** pendant un usinage |
| **Pause** / **Reprise** | Met en pause ou relance le mouvement en douceur (jaune, devient vert *Reprise* en pause) |
| **STOP** | Arrêt complet de l'usinage, sans perdre la position (plaque rouge à cadre jaune) |

| Couleur | États |
|---|---|
| Vert | *Prêt* : la machine attend |
| Bleu | *Usinage* : un programme tourne |
| Jaune | *Pause*, *Porte*, *Changement d'outil* : la machine attend une action de ta part |
| Rouge | *Alarme* : la machine refuse de bouger tant que l'alarme n'est pas levée |
| Violet | *Déplacement*, *Prise d'origine*, mode test |
| Gris | *Déconnecté* |

### Les règles qui valent partout

- **Confirmer en deux appuis.** Ce qui ne se rattrape pas (supprimer un fichier, Zéro XYZ,
  réinitialiser le contrôleur, éteindre le CB1, reprendre après un changement d'outil, effacer
  la carte de hauteurs) demande un second appui : au premier, le bouton passe au **jaune** et
  affiche « Appuie encore pour confirmer ». Sans second appui dans les 4 secondes, il revient à
  son état normal.
- **Le pavé numérique.** Un appui sur un champ de valeur (épaisseur, pas, position…) ouvre un
  pavé : tape la valeur puis **Valider**. Une valeur hors des bornes est refusée. Les réglages
  saisis sont mémorisés sur le CB1.
- **Le verrouillage pendant l'usinage.** Au lancement, l'écran se verrouille : un doigt posé
  par mégarde ne lance rien. **Pause** et **STOP** restent actifs. Pour toucher au reste,
  **maintiens Libérer l'écran** ; **Verrouiller** le reverrouille.
- **Un bouton grisé** est refusé dans l'état actuel (machine en mouvement, origine pas faite,
  usinage en cours…). Un ordre refusé (console, macro, page web) donne sa raison dans le message
  du haut.

![Confirmer en deux appuis : au premier, le bouton passe au jaune.](img/20-reset-arme.png)
<!-- repères: 486,490 -->

### Le vocabulaire

- **Coordonnées machine** : la position absolue de la machine, fixée par la **prise d'origine**
  (les fins de course). Elles ne changent jamais d'elles-mêmes. Elles s'affichent en petit sous
  chaque axe (« machine −87.500 »).
- **Coordonnées pièce** (les gros chiffres) : la position par rapport au **zéro que tu définis**
  sur ta pièce. C'est ce zéro que le programme G-code utilise.
- **Faire le zéro** : dire à la machine « ici, c'est X0 / Y0 / Z0 de ma pièce ». Le zéro est
  gardé dans la carte GRBL, même après une extinction.
- **Repère de travail** (G54 à G59) : six emplacements pour six zéros différents. **G54 suffit
  pour une seule pièce** ; les autres servent si tu veux garder plusieurs zéros (deux étaux, par
  exemple).
- **Palper** : descendre lentement la fraise jusqu'à ce qu'elle touche le palpeur, pour mesurer
  une hauteur au lieu de la viser à l'œil.

## 1.2 Tableau

La page de travail : voir la position, déplacer la fraise, faire les zéros.

**Panneau Position**

| Élément | Ce que tu lis / ce que ça fait |
|---|---|
| **X / Y / Z** en gros | Position pièce de la fraise |
| « machine … » en petit | Position machine |
| Appui sur le chiffre (crayon) | **Saisir une position** : la position actuelle prend la valeur tapée (ex. X = −3.1 si la fraise touche le bord gauche de la pièce et que son rayon fait 3 mm, voir 2.5) |
| **0** à droite d'un axe | Zéro de cet axe seul |
| **Zéro XY** | La position actuelle devient X0 Y0 de la pièce |
| **Zéro XYZ** | Idem pour les trois axes (deux appuis : **Confirmer XYZ**) |
| **G54** (en haut du panneau) | Ouvre le choix du repère de travail |

**Panneau Déplacement**

| Élément | Rôle |
|---|---|
| **Réglages XY / Z** | Choisit les axes réglés par les rangées dessous. XY et Z gardent chacun leur pas et leur vitesse ; Z va au plus à 1 000 mm/min |
| **Pas à pas** / **Continu (maintenir)** | Pas à pas : chaque appui avance du pas choisi. Continu : la machine bouge tant que tu gardes le doigt appuyé |
| **Pas** | 0.01 à 100 mm ; **Autre…** pour saisir une autre valeur (ex. 2.5) |
| **Vitesse** | 100 à 3 000 mm/min |
| Croix **X− X+ Y− Y+** et diagonales | Déplacement. **X+** = vers la droite, **Y+** = vers le fond |
| **Annuler** (centre de la croix) | Arrête un déplacement en cours |
| **Z+ / Z−** | Monter / descendre |
| **Macros…** | Ouvre la liste des macros (voir 1.10) ; un appui lance la macro aussitôt |
| **Z en haut** | Remonte la fraise en haut de la course (après la prise d'origine seulement) |
| **Aller à X0 Y0** | Va au-dessus du zéro pièce, **à la hauteur actuelle** : remonte Z avant ! |
| **Aller à Z0** | Descend au zéro Z (le dessus de la pièce) : pratique pour vérifier le zéro |

Une fois la prise d'origine faite, la machine s'arrête **au bout de sa course** au lieu d'aller
taper une butée : un pas trop grand est raccourci, un appui vers une butée déjà atteinte est
refusé. **Aller à X0 Y0** et **Aller à Z0** sont refusés tant que la prise d'origine n'est pas
faite, ou si le zéro est hors course.

**Panneau Défonceuse** : l'avance en cours (mm/min) pendant un usinage. Sans relais, il rappelle
que la défonceuse s'allume et se coupe à **son interrupteur**. Avec un relais (voir 1.10), les
boutons **Marche (M3)** / **Arrêt (M5)** et l'état de la broche apparaissent.

![Pas saisi avec Autre… (ici 2.5 mm).](img/06-deplacement.png)
<!-- repères: 940,190 621,391 531,303 735,458 114,343 200,150 -->

1. **Pas** : 10 ou 100 pour approcher, puis 1 et 0.1 pour viser ; **Autre…** pour une valeur à toi.
2. **X+** / X− : gauche-droite.
3. **Y+** / Y− : avant-arrière.
4. **Z−** pour descendre près de la pièce.
5. **Zéro XY**.
6. Appui sur le chiffre pour saisir une position ; bouton **0** pour un seul axe.

## 1.3 Palpage

Deux onglets : **Palpage Z** (le zéro Z avec le palpeur, à chaque fraise) et **Autonivelage PCB**
(mesure de la planéité d'un circuit imprimé).

> L'écran appelle ton palpeur « la plaque » : c'est le petit bloc Genmitsu à voyants sur lequel
> la fraise vient toucher, la pince crocodile étant sur la fraise.

### Onglet Palpage Z

![Page Palpage, onglet Palpage Z.](img/04-palpage.png)
<!-- repères: 106,76 600,196 300,262 1000,90 180,450 118,532 1000,157 1000,259 -->

1. Onglets **Palpage Z** et **Autonivelage PCB**.
2. **Épaisseur de la plaque** : la hauteur de ton palpeur (voir 2.1, étape D).
3. **Descente maximale**, **Vitesse de palpage**, **Dégagement après contact**.
4. **Voyant de contact** : *Pas de contact* / *Contact* (vert).
5. Z et ses boutons **Z+ / Z−**, avec les mêmes pas que le Tableau.
6. **Palper Z**.
7. **Dernier palpage** : le résultat.
8. **Déroulement** : les étapes, pour mémoire.

| Réglage | Sens | Valeur conseillée |
|---|---|---|
| **Épaisseur de la plaque** | Hauteur du palpeur, du dessous (posé sur la pièce) au point que touche la fraise | Mesurée au pied à coulisse, puis vérifiée (2.1, étape D) |
| **Descente maximale** | Distance au-delà de laquelle la fraise abandonne si elle ne touche rien | 10 mm : place la fraise à moins de 10 mm au-dessus du palpeur |
| **Vitesse de palpage** | Vitesse de descente (1 à 100 mm/min) | 20 mm/min : plus vite, la mesure est moins juste et la fraise fine peut casser |
| **Dégagement après contact** | De combien la fraise remonte après le contact | 4 mm |

**Palper Z** fait descendre la fraise lentement jusqu'au contact, puis règle le zéro : le dessus
de la pièce (sous le palpeur) devient **Z0**, et la fraise remonte du dégagement. Le panneau
**Dernier palpage** affiche « Réussi » dans un encadré vert, ou la raison de l'échec dans un
encadré rouge.

### Onglet Autonivelage PCB

Réservé aux circuits imprimés. Il est détaillé en 2.10.

![Palpage › Autonivelage PCB.](img/18-autonivelage.png)
<!-- repères: 300,196 118,288 430,288 1000,90 1000,157 714,348 714,412 1000,501 -->

1. **Pas de la grille** (3 à 10 mm) et **Marge autour de la coupe** ; la zone, le nombre de points et la durée s'affichent dessous.
2. **Palper la grille**.
3. **Contrôle de planéité** : 4 coins et le centre, sans toucher au zéro ni à la carte.
4. Voyant de contact.
5. **Carte de hauteurs** : hauteurs et écart (bordure jaune au-delà de 0,15 mm).
6. **Autonivelage : inactif / actif**.
7. **Effacer la carte** (deux appuis).
8. **Planéité** : résultat du contrôle.

## 1.4 Surfaçage

Crée un programme qui aplanit le dessus d'une pièce (ou le plateau martyr). Utilisation en 2.11.

![Page Surfaçage.](img/19-surfacage.png)
<!-- repères: 330,136 600,328 1000,93 118,532 -->

1. Zone à surfacer, diamètre de la fraise, recouvrement, profondeurs.
2. **Avance**.
3. **Déroulement** : les étapes, pour mémoire.
4. **Créer et charger le programme**.

| Réglage | Sens |
|---|---|
| **Longueur de la zone (X)** / **Largeur de la zone (Y)** | Taille du rectangle à surfacer, depuis le zéro X/Y (coin avant gauche) |
| **Diamètre de la fraise** | 22 mm par défaut (fraise à surfacer) |
| **Recouvrement des rangées** | Part de la largeur de fraise reprise d'une rangée à l'autre (40 %) |
| **Profondeur totale** | Épaisseur à enlever en tout |
| **Profondeur par passe** | Épaisseur enlevée à chaque passe |
| **Avance** | Vitesse de coupe (mm/min) |

La ligne de résumé donne le nombre de rangées, de passes et la durée. **Créer et charger le
programme** écrit `surfacage-LxL.nc` dans le dossier des fichiers et le charge : la page Usinage
le montre en 3D.

## 1.5 Fichiers

![Page Fichiers.](img/09-fichiers.png)
<!-- repères: 112,132 608,132 762,132 470,262 672,250 700,190 114,536 698,536 -->

1. Onglets **Fichiers**, **Clé USB** (si une clé est branchée) et **Historique**.
2. Ordre de la liste : **Date** ou **Nom**.
3. **Actualiser** relit la liste.
4. Un appui sur un fichier le choisit (ligne encadrée).
5. Badges **chargé** et **interrompu** (avec la ligne d'arrêt).
6. Aperçu, dimensions, nombre de lignes et durée du fichier choisi.
7. **Charger** *nom du fichier* : l'écran passe sur la page Usinage.
8. **Supprimer** (deux appuis : **Confirmer la suppression**).

- **Fichiers** : le dossier des programmes du CB1 (`/home/cnc/gcodes`). On y dépose les
  fichiers depuis la page web (1.9).
- **Dossiers** : **Nouveau dossier…** (en haut à droite) en crée un dans le dossier affiché. Un appui sur
  un dossier le choisit, un second appui ou **Ouvrir** l'ouvre ; **Dossier parent** remonte.
- **Renommer…** et **Déplacer…** agissent sur le fichier ou le dossier choisi. **Supprimer** sur un
  dossier efface aussi tout son contenu.
- **Durée** : calculée comme GRBL conduit la machine, avec ses réglages (`$11`, `$12`, `$110` à `$122`). Elle
  ne compte ni les pauses ni les changements de fraise.
- **Clé USB** : les fichiers d'une clé branchée sur le CB1.
- **Historique** : chaque usinage avec sa durée et sa fin. Un usinage interrompu se recharge avec
  **Recharger**, puis se reprend à la ligne enregistrée (2.9).
- Le fichier chargé ne peut être ni supprimé, ni remplacé, ni renommé.

Au chargement, l'écran lit tout le fichier et **refuse** ce qui ferait faire n'importe quoi à la
machine : ligne trop longue pour GRBL, commande `$` dans le programme, G92 / G10 / G43.1 qui
déplacent le zéro, G43 que GRBL ne connaît pas, M6 dans un programme en relatif, commentaire mal
fermé. Le message dit quelle ligne corriger
(Partie 3).

## 1.6 Usinage

![Page Usinage, programme chargé.](img/10-usinage-charge.png)
<!-- repères: 106,126 298,126 479,126 125,440 500,569 1010,118 996,258 716,352 884,352 1000,445 -->

1. **Dessus / 3D / Face** : angle de vue.
2. **Pivoter / Déplacer** : ce que fait le glissé du doigt sur la vue.
3. Loupes : zoom ; **Ajuster** : recadrer.
4. Les axes **rouge / vert / bleu** marquent ton zéro (X / Y / Z).
5. Légende des couleurs.
6. Position de la fraise, toujours visible.
7. Lignes, durée estimée ; **Bornes** pour le détail.
8. **Démarrer** (devient **Tester** en mode test).
9. **Reprendre…** à une ligne.
10. **Corrections** : avance et rapides.

**La vue du parcours** :

- bleu = coupes (foncé en profondeur, clair près de la surface) ; gris = déplacements rapides ;
  vert = déjà usiné ; blanc = la fraise ;
- les axes X (rouge), Y (vert) et Z (bleu) partent de **ton zéro** ;
- le **cadre gris** = la course de la machine : le dessin doit être **dedans**.

**Le panneau Usinage** : nom du fichier, nombre de lignes et durée estimée, **Bornes** (X, Y, Z
mini et maxi du programme : la profondeur est le Z mini), puis pendant l'usinage le pourcentage,
la barre, les lignes, le temps écoulé et le temps restant.

**Démarrer** est grisé, avec un encadré jaune **« Lancement bloqué : à régler d'abord »** sur la
vue, quand l'écran sait que l'usinage tournerait mal : prise d'origine pas faite, programme qui
sortirait de la course depuis ton zéro, repère différent de celui du programme, GRBL resté en
pouces ou en relatif. L'encadré dit quoi corriger (Partie 3).

**Corrections** (pendant l'usinage) :

| Rangée | Effet |
|---|---|
| **Avance** −10 / −1 / 100 % / +1 / +10 | Ralentit ou accélère la coupe, en % de l'avance du programme ; le bouton du milieu revient à 100 % |
| **Rapide** 25 % / 50 % / 100 % | Ralentit les déplacements rapides (hors matière) |

**Reprendre…** demande un numéro de ligne : la fraise remonte, va au point de départ de cette
ligne, redescend, puis continue le programme. Sert à reprendre un usinage interrompu (2.9).
Les numéros sont ceux du fichier ouvert dans un éditeur de texte, commentaires et lignes vides
compris, comme dans les messages, l'avancement et l'historique. Sur un commentaire ou une ligne
vide, la reprise part de la ligne de G-code suivante.

![Lancement bloqué : l'encadré jaune dit quoi régler, Démarrer est grisé.](img/17-hors-limites.png)
<!-- repères: 664,196 716,352 -->

## 1.7 Console

![Page Console après un appui sur Réglages ($$).](img/03-console-reglages.png)
<!-- repères: 572,536 114,536 820,78 926,78 600,250 996,466 -->

1. **Réglages ($$)**, **Décalages ($#)**, **État G ($G)**, **Version ($I)**.
2. **Saisir du G-code…** : taper une commande au clavier tactile.
3. **Masquer ok** : cache les réponses « ok » de GRBL.
4. **Effacer** vide l'affichage.
5. Les réponses de la machine.
6. Encadré jaune : les limites logicielles de GRBL sont coupées (`$20=0`).

| Bouton | Ce que tu lis |
|---|---|
| **Réglages ($$)** | Tous les réglages de la carte GRBL |
| **Décalages ($#)** | Les zéros mémorisés (G54…G59) et le dernier palpage |
| **État G ($G)** | Les modes actifs (G90/G91, mm/pouces, repère…) |
| **Version ($I)** | Le firmware et ses options |

Quand tu remontes dans la console, **Aller en bas** y revient. Une commande tapée passe par les
mêmes contrôles que le reste : pendant un usinage ou un changement d'outil, certaines sont
refusées.

## 1.8 Machine

![Page Machine.](img/02-machine.png)
<!-- repères: 330,141 118,194 350,78 118,378 118,442 118,506 486,162 486,290 758,290 486,426 736,426 486,490 -->

1. État de la connexion.
2. Liste des ports série.
3. **Actualiser** relit la liste des ports.
4. **Connecter** / **Déconnecter**.
5. **Redémarrer le logiciel**.
6. **Éteindre le CB1…** (deux appuis).
7. **Repère de travail** G54 à G59.
8. **Prise d'origine** ($H).
9. **Déverrouiller** ($X).
10. **Mode test ($C)**.
11. **Réglages GRBL ($$)…**.
12. **Réinitialiser le contrôleur** (deux appuis).

| Panneau | Bouton | Quand s'en servir |
|---|---|---|
| Connexion | **Connecter** / **Déconnecter**, **Actualiser** | L'écran se connecte tout seul ; à la main seulement si plusieurs ports USB sont présents ou après avoir débranché la CNC |
| Connexion | **Redémarrer le logiciel** | L'écran ne répond plus normalement |
| Connexion | **Éteindre le CB1…** | Avant de couper le courant |
| Repère de travail | **G54** … **G59** | Changer de zéro mémorisé. Le zéro et le palpage s'appliquent au repère actif |
| Prise d'origine | **Prise d'origine** | À chaque allumage, et après une alarme ou un débranchement. Lève aussi une alarme |
| Prise d'origine | **Prise d'origine Z** | N'apparaît que si le firmware la propose (`$I` avec l'option H) |
| Prise d'origine | **Déverrouiller** | Sortir d'une alarme sans refaire l'origine (déconseillé : la position peut être fausse) |
| Contrôleur | **Mode test ($C)** | Faire lire un fichier par GRBL sans bouger, pour y trouver les erreurs |
| Contrôleur | **Réglages GRBL ($$)…** | Lire les réglages de la carte, avec leur signification (lecture seule ; **Relire**) |
| Contrôleur | **Réinitialiser le contrôleur** | Redémarrer la carte GRBL : après une alarme de fin de course, ou pour sortir du mode test |

## 1.9 La page web (PC ou téléphone)

Ouvre `http://adresse-du-cb1/` dans le navigateur du PC ou du téléphone, sur le même réseau. Rien
à installer. La page a les mêmes noms, les mêmes couleurs et les mêmes règles que l'écran.

![La page web.](img/21-web.png)
<!-- repères 1609x1221: 260,22 1376,12 1478,12 230,158 240,593 380,290 378,1025 500,1117 1183,154 1594,381 1400,710 -->

1. Bande d'état, voyants X Y Z (fins de course), P (palpeur), D (porte).
2. **Pause** / **Reprise** (touche Espace).
3. **STOP** (touche Échap pendant un usinage ou un déplacement).
4. **Position** : zéros, bouton **G54** pour le repère.
5. Panneaux repliables : **Connexion**, **Déplacement**, **Prise d'origine**, **Palpage Z**, **Autonivelage PCB**, **Surfaçage**, **Broche**, **Macros**, **Contrôleur**.
6. Vue 3D du programme chargé, ou l'aperçu d'un fichier de la liste.
7. **Démarrer** et **Reprendre…** ; un bouton grisé dit pourquoi sous la barre.
8. **Corrections**.
9. **Fichiers** / **Clé USB** / **Historique** : glisse un fichier sur la liste pour l'envoyer.
10. Menu **⋮** d'un fichier : **Aperçu**, **Télécharger**, **Renommer…**, **Déplacer…** (vers un autre dossier), **Supprimer** (deux appuis).
11. **Console** : **Masquer ok**, **Effacer** ; ↑ / ↓ rappellent les commandes précédentes.

Ce que la page web fait en plus de l'écran :

- **Envoyer des fichiers** : glisse-les sur la liste, ou **Envoyer…**. Un fichier du même nom
  existe ? La page demande s'il faut le remplacer (**Annuler** est choisi d'office).
  **Nouveau dossier…**, **Rechercher…**, tri par date, nom, taille, dimensions ou durée.
- **Modifier les macros…** (panneau Macros) : nom, puis les commandes séparées par « ; », sans
  accent ni `! ~ ?`. **Ajouter**, puis **Enregistrer** (l'écran les reçoit aussitôt).
- **Caméra** : l'image de la webcam USB, pour surveiller l'usinage à distance.
- **Clavier** : souris sur la croix de déplacement, flèches pour X et Y, Page↑ / Page↓ pour Z.
  Partout : **Espace** = pause / reprise, **Échap** = STOP pendant un usinage ou un déplacement.

**Qui a la main ?** Les deux. C'est l'état de la machine qui décide : pendant un usinage, seuls
Pause, Reprise, STOP et les corrections sont acceptés, d'où qu'ils viennent. Chaque action venue
du PC s'affiche sur l'écran (« Depuis le PC : … ») pour la personne devant la machine. L'écran
verrouillé ne bloque pas le PC. En déplacement continu depuis le PC, si le navigateur se ferme ou
perd le Wi-Fi, la machine s'arrête en moins d'une seconde.

## 1.10 Ce que tu peux configurer

| Quoi | Où | Gardé |
|---|---|---|
| Palpeur : hauteur, descente, vitesse, dégagement | Palpage › Palpage Z (pavé) | Oui |
| Grille d'autonivelage : pas, marge | Palpage › Autonivelage PCB | Oui |
| Surfaçage : zone, fraise, recouvrement, profondeurs, avance | Surfaçage | Oui |
| Pas et vitesse de déplacement | Tableau › Déplacement | Pendant la session |
| Repère de travail | Machine, ou bouton **G54** du Tableau | Dans la carte GRBL |
| Macros (6 au plus) | Page web › Macros › **Modifier les macros…** | Oui |
| Réglages GRBL (`$…`) | Console › **Saisir du G-code…** (`$130=400`, par ex.) | Dans la carte GRBL |

Les réglages de l'écran sont aussi dans deux fichiers texte du CB1, modifiables à la main
(logiciel redémarré ensuite : **Machine → Redémarrer le logiciel**) :

- `~/.config/cnc-ecran/reglages.txt` : les valeurs ci-dessus (`palpage_epaisseur_plaque`,
  `palpage_descente_max`, `palpage_vitesse`, `palpage_degagement`, `nivelage_pas`,
  `nivelage_marge`, `surfacage_…`), plus `broche_relais` : mets `1` si un jour un relais branché
  sur la sortie broche de la carte commande la défonceuse (les boutons **Marche (M3)** /
  **Arrêt (M5)** apparaissent alors, et `broche_vitesse` donne la vitesse envoyée).
- `~/.config/cnc-ecran/macros.txt` : une macro par ligne, `Nom | commande ; commande`. Macro
  fournie : *Au-dessus du zéro* (remonte, va en X0 Y0, descend à Z5).

> Les macros ne sont **pas** contrôlées par rapport à la course. Commence une macro qui bouge par
> `G21 G90` (mm, absolu), et n'y mets ni `G53 G0 X0 Y0` ni `G28`, qui vont sur les contacts
> d'origine.

> **Ne modifie pas les réglages `$` de GRBL sans savoir ce qu'ils font.** Ceux qui comptent sont
> expliqués en 2.1, étape C.

---

# Partie 2 — Utiliser la CNC

## 2.1 Mise en place (une seule fois)

### A. Branchements

1. **Alimente le CB1 avec une alimentation 5 V 3 A dédiée**, pas un chargeur de téléphone
   multiport (cause des coupures).
2. Écran : câble **HDMI** et câble **USB** (pour le tactile).
3. CNC : câble **USB** de la carte de la machine vers le CB1.
4. Palpeur : branche son câble sur la **prise palpeur (Probe)** de la carte de la machine. Le
   **voyant bleu** du palpeur s'allume : il est alimenté et relié à la carte.
5. Caméra éventuelle : branche-la **après** le démarrage du CB1, ou sur un hub USB alimenté.

### B. Premier démarrage

1. Allume la CNC, puis le CB1. L'écran démarre seul et se connecte seul à la CNC (message
   « Connecté à /dev/ttyUSB0 », bande grise qui passe au vert ou au rouge).
2. Si l'écran dit « Plusieurs ports USB » : **Machine** → choisis le bon port → **Connecter**.
3. Sur le PC, ouvre `http://adresse-du-cb1/` : la même bande d'état doit s'afficher.
4. Fais une **prise d'origine** (**Machine → Prise d'origine**), main près de l'arrêt d'urgence :
   la machine monte en Z, puis va dans son coin d'origine. La bande repasse au vert **Prêt**.
   Si un axe part dans le mauvais sens ou ne s'arrête pas sur son contact : **arrêt d'urgence**,
   et ne va pas plus loin avant d'avoir vérifié `$23` (étape C).
5. Le **coin d'origine** est **à l'avant gauche, en haut** (`$23=3`, lu sur ta carte). Après la
   prise d'origine, la position machine y vaut 0, 0, 0 : on va vers la pièce avec **X+** (droite),
   **Y+** (fond) et **Z−** (descendre), donc X et Y machine positifs, Z machine négatif.

### C. Vérifier les réglages GRBL

Dans **Console**, appuie sur **Version ($I)** puis **Réglages ($$)**. Les réglages se lisent
aussi, avec leur signification, dans **Machine → Réglages GRBL ($$)…**.

Valeurs lues sur ta carte le 13/12/2026 (GRBL 1.1f « ARM32 V3.8 », options `VZL`) :

| Réglage | Sur ta carte | Pourquoi |
|---|---|---|
| `$22` | `1` | Prise d'origine activée : sans elle, l'écran ne peut pas contrôler la course |
| `$23` | `3` | Sens de la prise d'origine : X et Y vers l'avant gauche, Z vers le haut |
| `$130` `$131` `$132` | 400 / 400 / 80 mm | La course de chaque axe : l'écran s'en sert pour refuser ce qui sortirait de la machine |
| `$27` | 1 mm | Dégagement après les contacts d'origine |
| `$21` | `1` | Fins de course actifs : un contact touché arrête tout (alarme) |
| `$100` `$101` `$102` | 800 pas/mm | À contrôler une fois : un déplacement de 100 mm doit mesurer 100 mm à la règle |
| `$110` `$111` `$112` | 2 000 mm/min | Plafond des déplacements |
| `$120` `$121` `$122` | 20 mm/s² | Accélérations (douces) |
| `$13` | `0` | Positions en mm (l'écran refuse de lancer en pouces) |
| `$20` | `0`, à passer à `1` | Limites logicielles (ci-dessous) |

L'option `Z` de `$I` veut dire que la prise d'origine met la position machine à 0 : **Z en haut**
remonte donc à Z0 machine. Il n'y a pas d'option `H` : pas de bouton **Prise d'origine Z**.

**Activer les limites logicielles.** Livrée à `$20=0`, GRBL ne contrôle pas la course des
commandes tapées en console ni des macros (l'écran contrôle déjà les déplacements et les
programmes ; la Console le signale dans un encadré jaune). Pour l'activer :

1. Prise d'origine faite, amène chaque axe au bout de sa course au pas de 1 mm, sans toucher la
   butée, et note la distance lue en coordonnées **machine**.
2. Dans **Console → Saisir du G-code…**, règle `$130`, `$131`, `$132` légèrement en dessous
   (ex. `$132=79`).
3. Envoie `$20=1`, puis refais une **prise d'origine**.

Une commande qui sortirait de la course est alors refusée par GRBL au lieu d'aller taper un fin de
course.

### D. Régler le palpeur

Le palpeur Genmitsu est un petit bloc à deux voyants : **bleu** = relié à la carte, **rouge** = la
fraise le touche. La **pince crocodile** se met sur la fraise ; quand la fraise touche le dessus du
palpeur, le circuit se ferme.

1. **Teste le contact** : page **Palpage**, touche le dessus du palpeur avec la pince. Le voyant
   rouge du palpeur s'allume et le voyant de l'écran passe de *Pas de contact* à *Contact*. Si
   l'écran ne change pas, ne palpe **pas** : la fraise descendrait dans le palpeur. Vérifie le
   câble sur la prise Probe de la carte.
2. **Mesure sa hauteur** au pied à coulisse : du dessous (la face posée sur la pièce) au dessus (la
   face que touche la fraise). Saisis-la dans **Épaisseur de la plaque**.
3. **Vérifie-la sur la machine**, une fois :
   1. Pose une chute de bois plane sous la fraise, palpeur dessus. Pince sur la fraise.
   2. Fraise à 5 mm environ au-dessus du palpeur → **Palper Z**. Retire palpeur et pince.
   3. Descends au pas de 1 jusqu'à Z = 1, puis au pas de 0.1 en glissant une **feuille de papier**
      (0,1 mm) sous la fraise : arrête-toi quand le papier est pincé.
   4. Lis Z. Si Z = 0.1, la hauteur est juste. Sinon, corrige :
      **nouvelle hauteur = hauteur saisie − (Z lu − 0.1)**.
      Exemple : hauteur saisie 15.35, papier pincé à Z = 0.4 → nouvelle hauteur 15.05.
   5. Refais 2 à 4 jusqu'à lire Z = 0.1 (±0.05).
4. Laisse **Descente maximale 10 mm**, **Vitesse 20 mm/min**, **Dégagement 4 mm**.

### E. Premier essai à vide

Avant la première vraie pièce, fais tourner un programme dans le vide :

1. Prise d'origine, **Zéro XY** au milieu du plateau.
2. Descends la fraise à 20 mm au-dessus du plateau et appuie sur **0** de Z : le zéro Z est
   « en l'air », la fraise ne touchera rien.
3. Charge un petit programme, **Démarrer**, **défonceuse éteinte**. Regarde les mouvements, essaie
   **Pause**, **Reprise**, les **Corrections**, puis **STOP**.

## 2.2 Préparer le fichier en FAO (sur le PC)

Quelle que soit la FAO :

- Post-processeur **GRBL**, unités en **mm**, programme en **absolu (G90)**.
- **Origine du programme** au **coin avant gauche, sur le dessus du brut** : c'est là que tu
  feras le zéro sur la machine. Une autre origine marche aussi, à condition de faire le zéro au
  même endroit.
- **Vitesse de rotation** : la défonceuse se règle à **sa molette**, pas par le programme.
  Note la vitesse prévue en FAO et la position de molette qui y correspond (tableau sur la
  défonceuse).
- Pas de commande `$`, `G92`, `G10`, `G43` ni `G43.1` dans le fichier : l'écran fait les zéros
  et refuse ces lignes au chargement.
- Extensions acceptées : `.nc`, `.gcode`, `.ngc`, `.tap`, `.gc`, `.cnc`.
- **Commentaires** : `( … )`, n'importe où dans la ligne, et tout ce qui suit un `;`. L'écran les
  retire avant les contrôles et ne les envoie pas : ils peuvent être aussi longs que tu veux et
  contenir des accents. Une parenthèse jamais fermée, ou une `)` sans `(`, fait refuser le
  fichier : un commentaire s'arrête à la première `)`, donc pas de parenthèses dans un
  commentaire.
- **80 caractères** : GRBL lit au plus 79 caractères par ligne. On compte la ligne telle
  qu'elle part, sans commentaires ni espaces : `G1 X10 (texte) Y5 F150` compte 11 caractères
  (`G1X10Y5F150`). Une ligne de G-code plus longue est refusée au chargement.

**Une fraise ou plusieurs ?** Deux façons de faire un travail à plusieurs fraises :

| | Un fichier par fraise | Un seul fichier avec changements d'outil (M6) |
|---|---|---|
| Principe | Tu lances chaque fichier l'un après l'autre et changes de fraise entre deux | Le programme s'arrête tout seul à chaque `M6` et attend la nouvelle fraise |
| Marche avec | Toutes les FAO, **obligatoire avec Fusion 360 perso** | Vectric, FreeCAD (avec le bon post-processeur) |
| À l'écran | 2.8, méthode A | 2.8, méthode B |

### Fusion 360 (licence personnelle)

1. *Setup* : **WCS** sur le **coin avant gauche, dessus du brut** (*Stock box point*). Brut à la
   taille réelle de ta pièce.
2. Post-processeur **Grbl**, unités mm.
3. La licence personnelle **n'écrit pas de changement d'outil** : poste **un fichier par fraise**
   (sélectionne les opérations d'une même fraise, puis *Post Process*). Nomme-les dans l'ordre :
   `piece-1-fraise6.nc`, `piece-2-fraise3.nc`…
4. La licence personnelle transforme aussi les rapides en déplacements à vitesse de coupe : le
   programme dure plus longtemps, c'est normal.
5. Si l'écran refuse une ligne `G28` ou `G53` en fin de programme (Partie 3), change le réglage du
   post-processeur pour les retraits de sécurité, ou supprime la ligne.

### Vectric (VCarve, Aspire, Cut2D)

1. *Job Setup* : origine **XY en bas à gauche**, **Z zéro sur le dessus du matériau**, mm.
2. **Une fraise** : *Save Toolpath* avec le post-processeur GRBL en mm.
3. **Plusieurs fraises en un fichier** : coche « tous les parcours visibles dans un seul fichier »
   avec un post-processeur GRBL qui gère les changements d'outil. Si Vectric ne le propose pas,
   enregistre **un fichier par fraise**.

### FreeCAD (atelier CAM)

1. Origine du *Job* au coin avant gauche, dessus du brut.
2. Post-processeur **grbl**, avec les arguments `--no-tlo` (FreeCAD écrirait un `G43` que GRBL ne
   connaît pas) et, pour plusieurs fraises dans un fichier, `--tool_change` (écrit les `M6`).
   Vérifie ces arguments dans l'aide du post-processeur de ta version.

### FlatCAM (circuits imprimés)

Un fichier par opération : **isolation**, **perçage**, **détourage**, chacun avec sa fraise.
FlatCAM écrit des lignes droites (pas d'arcs), ce que demande l'autonivelage. Voir 2.10.

**Vérifier le fichier** : ouvre-le dans un éditeur de texte et cherche `M6` : s'il y en a, c'est
un fichier avec changements d'outil (méthode B), sinon un fichier par fraise (méthode A).

**Envoyer le fichier sur le CB1** : page web `http://adresse-du-cb1/`, onglet **Fichiers**, glisse le
fichier sur la liste (ou **Envoyer…**). Il apparaît sur l'écran dans **Fichiers**. Une clé USB
branchée sur le CB1 marche aussi (onglet **Clé USB**).

## 2.3 Allumer et faire la prise d'origine

À **chaque allumage** :

1. Allume la CNC, puis le CB1. Attends la bande verte **Prêt** (ou rouge **Alarme** : normal au
   démarrage sur certaines cartes).
2. Vérifie que rien ne gêne la course (brides, aspirateur, câble du palpeur).
3. **Machine → Prise d'origine**. La bande passe au violet, la machine monte puis va dans son coin.
   La bande repasse au vert **Prêt**.

Sans prise d'origine, la machine ne sait pas où elle est : l'écran refuse **Démarrer**,
**Reprendre…**, **Z en haut** et les **Aller à**. Tes zéros pièce sont conservés d'une fois sur
l'autre : la prise d'origine les remet au bon endroit.

## 2.4 Brider la pièce et monter la fraise

1. **Brider** : pièce à plat sur le plateau, serrée par des brides **hors du parcours** de la
   fraise. Note la hauteur des brides : la fraise doit passer au-dessus entre deux coupes.
2. **Monter la fraise** : défonceuse **éteinte**, fraise enfoncée dans la pince d'au moins les
   deux tiers de sa queue, écrou serré. Ne la sors pas plus que nécessaire.
3. Allume l'aspiration si tu en as une, mets tes lunettes.

## 2.5 Faire le zéro X et Y

Le zéro X/Y doit être au point qui sert d'origine dans la FAO : en général le **coin avant
gauche** de la pièce. Tout se fait sur la page **Tableau**, défonceuse **éteinte**.

### Méthode 1 : à l'œil (pièce brute, précision ±0,5 mm)

1. **Réglages XY**, pas de 10 puis 1 : amène la fraise près du coin avec **X+** et **Y+**.
2. Descends en **Z−** jusqu'à 1 ou 2 mm au-dessus de la pièce pour bien viser.
3. Au pas de 0.1, place l'axe de la fraise juste au-dessus du coin (regarde de face, puis de côté).
4. **Zéro XY**. X et Y affichent 0.000.
5. Remonte de quelques mm (**Z+**).

Une fraise pointue (V) vise plus précisément qu'une fraise droite.

### Méthode 2 : au papier sur les bords (précision ±0,1 mm)

On amène le **côté** de la fraise contre le bord de la pièce, puis on dit à l'écran que le centre
de la fraise est à un rayon du bord. Exemple avec une fraise de **6 mm** (rayon 3) :

1. **Bord gauche (X)** : fraise à gauche de la pièce, descendue **plus bas que le dessus** de la
   pièce (2 ou 3 mm sous le dessus), à quelques mm du bord.
2. Glisse une feuille de papier entre la fraise et le bord. Au pas de 0.1, avance en **X+** jusqu'à
   ce que le papier soit pincé.
3. Appuie sur le chiffre de **X** et saisis **−3.1** (rayon 3 + papier 0,1 ; négatif parce que le
   centre de la fraise est à gauche du bord).
4. **Remonte en Z+ au-dessus de la pièce** avant tout autre déplacement.
5. **Bord avant (Y)** : même chose devant la pièce, en avançant en **Y+**, puis saisis **−3.1**
   pour Y. Remonte.
6. Contrôle : **Aller à X0 Y0** (fraise bien au-dessus de la pièce) : la fraise doit être pile
   au-dessus du coin.

## 2.6 Faire le zéro Z avec le palpeur

Le zéro Z doit être sur la surface qui sert de Z0 dans la FAO : en général le **dessus de la
pièce**. Il se refait **à chaque fraise**, car chaque fraise dépasse d'une longueur différente.

### Sur la machine

1. **Défonceuse éteinte.** Ne l'allume jamais avec la pince sur la fraise.
2. Avec **Z+ / Z−** (page Tableau ou Palpage), place la fraise **au-dessus de la pièce**, à un
   endroit plan et **pas encore usiné**.
3. **Pose le palpeur à plat sur la pièce**, sous la fraise : rien dessous (copeau, poussière),
   bien centré sous la fraise. Une fraise fine doit toucher le milieu du palpeur, pas son bord.
4. **Pince crocodile sur la fraise**, sur la queue lisse ou au-dessus des coupes, **pas sur les
   tranchants**. Range le câble pour qu'il ne passe pas entre la fraise et le palpeur.
5. Descends la fraise **entre 2 et 8 mm au-dessus du palpeur** (la descente maximale est de
   10 mm).

### À l'écran

1. Page **Palpage**, onglet **Palpage Z**.
2. **Teste le contact** : touche le palpeur avec la pince (ou la fraise avec le palpeur) : le
   voyant passe à *Contact*. Relâche : *Pas de contact*. Sinon, ne palpe pas.
3. **Palper Z**, main près de l'arrêt d'urgence. La fraise descend lentement ; le voyant rouge du
   palpeur s'allume au contact ; la fraise remonte de 4 mm.
4. **Dernier palpage** affiche « Réussi » (encadré vert) : le dessus de la pièce est **Z0**.
5. **Retire la pince et le palpeur**, range-les hors de la machine.

![Le palpage a réussi : le dessus de la pièce est Z0.](img/08-palpage-reussi.png)
<!-- repères: 996,252 118,532 -->

1. **Dernier palpage** : le résultat.
2. **Palper Z**.

Si le palpage échoue (« aucun contact ») : la fraise était trop haute (rapproche-la) ou la pince
mal mise. La machine passe en **Alarme** : **Déverrouiller** (en haut), puis recommence.

**Sans palpeur** : descends la fraise au pas de 0.1 en glissant une feuille de papier sous elle
jusqu'à ce qu'elle la pince, puis appuie sur **0** de Z. Le zéro est 0,1 mm trop haut, ce qui
suffit pour du bois.

**Pièce dont le dessus va être usiné** (surfaçage, poche sur toute la surface) : fais le zéro Z
sur le dessus d'origine **avant** d'usiner. Pour la fraise suivante, palpe sur une partie du
dessus d'origine **qui reste** (ou sur le plateau martyr si le zéro de la FAO est le dessous de
la pièce).

## 2.7 Lancer un usinage avec une seule fraise

1. **Prise d'origine** (2.3).
2. **Brider**, **monter la fraise** (2.4).
3. **Zéro XY** au coin de la pièce (2.5).
4. **Zéro Z** au palpeur (2.6). Retire pince et palpeur.
5. **Fichiers** → appuie sur le fichier → **Charger** *nom*. L'écran passe sur **Usinage**.
6. **Vérifie** sur la vue :
   - le dessin est **dans le cadre gris** (course de la machine) ;
   - vue **Dessus** : le dessin est placé comme prévu par rapport à ton zéro (axes rouge et vert) ;
   - **Bornes** : la profondeur (Z mini) est celle prévue, la taille correspond à la pièce ;
   - pas d'encadré jaune **« Lancement bloqué »**.
7. **Remonte la fraise** de quelques mm (Z+) si elle est près de la pièce.
8. Règle la **molette** de la défonceuse et **allume-la** à son interrupteur.
9. **Démarrer**. La bande passe au bleu **Usinage**, l'écran se verrouille.
10. **Surveille** les premières passes, main près de l'arrêt d'urgence. La partie usinée passe au
    vert ; à droite, le pourcentage, les lignes et le temps restant.
11. À la fin, message « Usinage terminé en … », barre verte, 100 %.
12. **Éteins la défonceuse**, puis **Tableau → Z en haut**. Dégage la pièce, aspire.

![Usinage en cours.](img/12-usinage-en-cours.png)
<!-- repères: 300,22 400,440 700,275 1000,300 1012,490 1012,546 604,12 774,12 906,12 -->

1. La bande passe au bleu **Usinage**.
2. La partie **déjà usinée en vert**, la fraise en blanc.
3. Pourcentage et barre de progression.
4. Lignes, temps écoulé et temps restant estimé.
5. **Avance** : −10 / −1 / 100 % / +1 / +10.
6. **Rapide** : 25 / 50 / 100 %.
7. **Verrouiller** / **Libérer l'écran** (maintenir appuyé).
8. **Pause** ; devient **Reprise**.
9. **STOP**.

**Facultatif — mode test** : **Machine → Mode test ($C)**, puis **Tester** à la place de Démarrer.
GRBL lit tout le fichier **sans bouger** et signale les erreurs. Pour en sortir : **Machine →
Réinitialiser le contrôleur** (deux appuis).

## 2.8 Lancer un usinage avec changement de fraise

Dans les deux méthodes, la règle est la même : **le zéro X/Y ne bouge pas, la pièce ne bouge
pas, seul le zéro Z se refait** avec la nouvelle fraise.

### Méthode A : un fichier par fraise (Fusion 360 perso, FlatCAM…)

1. Usine le **premier fichier** comme en 2.7, jusqu'au bout.
2. **Éteins la défonceuse**, **Tableau → Z en haut**.
3. **Change la fraise** (2.4). Ne touche ni à la pièce ni aux brides.
4. **Ne refais pas le zéro X/Y.**
5. **Refais le zéro Z** au palpeur (2.6), sur une partie du dessus **pas encore usinée**.
6. **Fichiers → Charger** le fichier suivant, vérifie la vue (2.7, étape 6).
7. Allume la défonceuse (molette réglée pour cette fraise), **Démarrer**.
8. Recommence pour chaque fichier.

Si tu as éteint la machine entre deux fichiers : **prise d'origine**, puis directement le zéro Z ;
le zéro X/Y est gardé dans la carte GRBL.

### Méthode B : un fichier avec changements d'outil (M6)

Le fichier contient des lignes `T2 M6` : à chacune, l'usinage s'arrête et attend.

1. Lance le fichier comme en 2.7, avec la **première fraise**.
2. Au `M6`, la machine s'arrête : la bande passe au jaune **Changement d'outil** et un encadré
   sur la vue dit quel outil installer (« Changement d'outil (T2) à la ligne 120… »).
   **La défonceuse tourne toujours** : **coupe-la à son interrupteur.**
3. Si l'écran est verrouillé, **maintiens Libérer l'écran**.
4. **Tableau → Z en haut**, **change la fraise**.
5. **Palpage → zéro Z** avec la nouvelle fraise (2.6), sur une partie du dessus pas encore
   usinée. **Ne refais pas le zéro X/Y.** Retire pince et palpeur.
6. **Rallume la défonceuse** (molette réglée pour la nouvelle fraise).
7. **Reprendre** dans la case de commande, en haut, puis **Confirmer** : le second appui confirme
   que la fraise tourne.
8. L'écran remonte Z en haut, revient au-dessus du point où le programme s'était arrêté (tu as pu
   déplacer la machine pendant le changement), remet le programme dans son état (avance, modes),
   puis continue.

![Le programme demande un nouvel outil : l'usinage attend.](img/15-changement-outil.png)
<!-- repères: 450,22 664,196 604,12 -->

1. La bande passe au jaune **Changement d'outil**.
2. L'encadré dit quel outil installer et quoi faire.
3. **Reprendre** (deux appuis) une fois l'outil changé, le zéro Z refait et la défonceuse rallumée.

Pendant le changement d'outil, l'écran refuse la prise d'origine, les zéros X/Y, le changement de
repère et les commandes `$` : ils décaleraient la suite de l'usinage. Si la nouvelle fraise est
bien plus longue, la reprise peut être refusée parce que le programme sortirait par le haut :
sors moins la fraise de la pince et refais le zéro Z.

## 2.9 Pendant l'usinage : pause, arrêt, reprise

| Besoin | Action |
|---|---|
| La fraise force, bruit, brûlure | **Corrections → Avance** −10 % ; à l'inverse +10 % si tout va bien |
| Les rapides font peur | **Corrections → Rapide** 50 % ou 25 % |
| Vérifier, souffler les copeaux | **Pause**, regarde, puis **Reprise** (écran verrouillé : libère-le d'abord) |
| Problème, mais sans danger | **STOP** : la machine freine puis s'arrête, la position est conservée. Éteins la défonceuse |
| Danger immédiat | **Arrêt d'urgence de la machine**, puis la défonceuse |

**Reprendre un usinage interrompu** (STOP, coupure, fraise cassée) :

1. Éteins la défonceuse, **Z en haut**. Fraise cassée : remplace-la et refais le **zéro Z**.
2. Après une alarme ou une coupure : **Prise d'origine** (les zéros sont gardés).
3. **Fichiers → Historique** : le fichier interrompu porte le badge *interrompu* avec sa ligne.
   **Recharger**.
4. **Usinage → Reprendre…** : la ligne enregistrée est proposée. Recule de quelques dizaines de
   lignes par prudence (la fraise repasse dans une coupe déjà faite, sans dommage).
5. Allume la défonceuse, valide : la fraise remonte, va au départ de la ligne, redescend et
   continue.

Si le fichier a été modifié entre-temps, la ligne n'est pas proposée : choisis-la toi-même.

## 2.10 Cas particulier : les circuits imprimés (autonivelage)

Une plaque de circuit imprimé n'est jamais parfaitement plane : un voile de 0,1 mm suffit pour que
l'isolation (0,1 mm de profondeur) coupe trop d'un côté et pas du tout de l'autre. L'autonivelage
mesure le cuivre sur une grille de points, puis corrige le Z du programme pendant l'usinage. La
fraise touche le **cuivre** directement, sans palpeur.

1. PCB bridé à plat (adhésif double face sur le martyr), **programme d'isolation chargé**.
2. **Prise d'origine**, **Zéro XY** au coin du PCB, **zéro Z approximatif** au palpeur.
3. **Pince sur le cuivre**, **hors de la zone de coupe** (entre deux points, la fraise passe à 1 mm
   au-dessus du cuivre et arracherait une pince posée dedans). Le voyant passe à *Contact* quand
   la fraise touche le cuivre.
4. **Palpage › Autonivelage PCB** : règle le **Pas de la grille** (5 mm) et la **Marge** (0,5 mm).
5. **Palper la grille**, main près de l'arrêt d'urgence. La machine refait le zéro Z sur le cuivre
   au premier point (avant gauche), puis palpe chaque point deux fois, en serpentin, à Z5 entre
   deux points : vérifie qu'aucune bride ne dépasse.
6. « Carte prête » : le panneau **Carte de hauteurs** donne l'écart. Au-delà de **0,15 mm**
   (bordure jaune), vérifie le bridage.
7. **Autonivelage : inactif** → appuie : **Autonivelage : actif**. Retire la pince.
8. Défonceuse allumée, **Démarrer**.

**Perçage et détourage** (fichiers suivants, méthode A) : ne refais **pas** la grille. Change de
fraise, puis **Palper Z** avec le palpeur posé **au-dessus de la zone gravée** : l'écran tient
compte de la carte. La carte vaut pour tous les programmes de la même plaque tant que le zéro X/Y
ne bouge pas ; elle est gardée à l'extinction et se réactive à la main.

**Contrôle de planéité** palpe les 4 coins et le centre sans toucher au zéro ni à la carte : utile
pour vérifier le bridage avant une grille.

Limites : pas d'arcs (G2/G3), ni de G92, G53, G28 ou palpage dans le programme (l'écran refuse et
donne la ligne). Un STOP ou une alarme pendant la grille : pas de carte, refais le zéro Z.

## 2.11 Cas particulier : surfacer une pièce ou le plateau martyr

Pour le bois ou le plastique, on ne corrige pas le programme : on **rend la pièce plane**.

1. **Surfaçage** : mesure la zone, règle les valeurs (1.4), **Créer et charger le programme**.
2. **Prise d'origine**, pièce bridée **sans bride dans la zone, ni à moins d'un rayon de fraise
   plus 1 mm des bords en X** : la fraise plonge hors de la pièce, à gauche, et la dépasse de
   chaque côté.
3. **Zéro XY** au coin avant gauche de la zone.
4. **Zéro Z sur le point le plus haut** de la pièce (palpeur) : la fraise n'enlève jamais plus
   d'une profondeur de passe à la fois.
5. Défonceuse allumée, **Démarrer**.

S'il reste des zones non surfacées, refais le zéro Z sur la surface usinée et relance. Pour une
pièce plane des deux côtés : surface une face, retourne la pièce, surface l'autre.

## 2.12 Ranger

1. Défonceuse éteinte, **Z en haut**, aspire.
2. **Machine → Éteindre le CB1…** → **Confirmer l'extinction**.
3. Attends l'écran noir, puis coupe le courant de la CNC et du CB1.

---

# Partie 3 — En cas de problème

## 3.1 Messages et remèdes

| Message / situation | Que faire |
|---|---|
| Bande **Alarme** (rouge) | Lis le message en haut. Après un fin de course (alarme 1 ou 2), GRBL ne répond plus : **Machine → Réinitialiser le contrôleur** d'abord. Puis **Déverrouiller** (en haut) et **Prise d'origine** |
| « Palpage : aucun contact » | La fraise n'a pas touché le palpeur : pince mal mise, câble du palpeur débranché (voyant bleu éteint), ou fraise à plus de 10 mm. **Déverrouiller**, rapproche, recommence |
| Le voyant de l'écran reste sur *Contact* | La pince touche la machine ou le palpeur, ou le câble est abîmé : ne palpe pas |
| **Erreur 15** : hors des limites | Le mouvement sortirait de la course. Souvent : zéro fait trop près d'un bord. Vérifie que le dessin est dans le cadre gris |
| « Lancement bloqué » : « Prise d'origine pas faite » | **Machine → Prise d'origine**. Les zéros sont conservés |
| « Lancement bloqué » : « Z : le programme monte jusqu'à… » ou « X va de … » | Le programme sortirait de la course depuis ton zéro : refais le zéro au bon endroit (Z sur le dessus de la pièce) |
| « Repère : le programme passe en G54… » | Le fichier choisit un autre repère que celui de l'écran. Choisis ce repère (bouton **G54**) et fais-y tes zéros, ou retire la ligne G54…G59 en FAO |
| « ligne … : G53 / G28 … hors de la course machine » | Le fichier va sur un contact d'origine (souvent `G28` ou `G53 G0 Z0` en fin de programme). Retire la ligne en FAO, ou remplace-la par `G53 G0 Z-1` |
| « Ligne N du fichier : commande $ … interdite » | Le post-processeur a ajouté `$H` ou `$X`. Retire-la ; fais la prise d'origine depuis l'écran |
| « Ligne N du fichier : G92 (ou G10, G43.1) déplace l'origine pièce » | Le fichier refait ses zéros : retire la ligne en FAO et fais les zéros depuis l'écran |
| « Ligne N du fichier : G43 (longueur d'outil) inconnu de GRBL » | Mauvais post-processeur (Fanuc, Mach3…) : régénère avec le post **GRBL**, et refais le zéro Z à chaque fraise |
| « Ligne N du fichier trop longue pour GRBL » | Plus de 79 caractères utiles (commentaires et espaces ne comptent pas) : régénère avec moins de décimales |
| « Ligne N du fichier : parenthèse « ( » jamais fermée » ou « « ) » sans « ( » » | Un commentaire mal fermé, ou une parenthèse dans un commentaire. Corrige la ligne N dans un éditeur de texte ou dans la FAO |
| « Ligne N … changement d'outil (M6) dans un programme en relatif (G91) » | Régénère le fichier en absolu (G90) |
| « Unités : GRBL est resté en pouces » ou « Mode relatif » | Tape `G21` (ou `G90`) dans la console, ou ajoute-le en tête du fichier |
| « Reprise impossible : depuis ce zéro Z, le programme sort de la course » | Après un changement d'outil : la nouvelle fraise dépasse trop. Sors-la moins de la pince et refais le zéro Z |
| « Zéro ou commande tout juste envoyé : relance dans un instant » | Rappuie sur **Démarrer** une seconde plus tard |
| « Course machine pas reçue ($130 à $132) » | Attends quelques secondes ; sinon vérifie ces lignes dans **Machine → Réglages GRBL ($$)…** |
| « Réglage de prise d'origine pas reçu ($22) » | Pareil, avec la ligne `$22` |
| « Décalage du zéro pièce pas reçu (WCO) » | Attends quelques secondes ; sinon **Machine → Actualiser → Connecter** |
| « Prise d'origine désactivée ($22=0) » | Console : `$22=1`, puis **Prise d'origine** |
| « $23 changé (ou $3, $100…, $130…) : refais la prise d'origine » | **Prise d'origine** |
| « GRBL ne répond plus » | Vérifie l'alimentation de la carte. L'écran se reconnecte seul ; **éteins la défonceuse** (elle tourne toujours), puis refais la prise d'origine |
| « G92 et G43.1 sont refusés » (console, macro) | Fais les zéros avec les boutons de l'écran : ils sont gardés en mémoire, contrairement à G92 |
| « Fraise hors de la carte de hauteurs » | Une carte d'autonivelage existe : palpe au-dessus du PCB, ou **Effacer la carte** |
| « Carte faite avec une autre origine X/Y » | Le zéro X/Y a bougé depuis la grille : refais la grille |
| « Autonivelage impossible, ligne N … arc (G2/G3) » | Exporte le programme en lignes droites |
| Le dessin sort du cadre gris | Mauvais zéro, ou origine différente de celle de la FAO |
| L'écran ne se connecte pas | Câble USB de la CNC ; **Machine → Actualiser → Connecter** |
| Un bouton ne réagit pas pendant l'usinage | L'écran est verrouillé : **maintiens Libérer l'écran** |
| Le CB1 s'éteint tout seul | Alimentation : 5 V 3 A dédiée |
| L'écran ne répond plus normalement | **Machine → Redémarrer le logiciel** |

## 3.2 Aide-mémoire (à imprimer)

**Chaque usinage**

1. Allumer la CNC puis le CB1 → **Machine → Prise d'origine**
2. Brider la pièce, monter la fraise (défonceuse éteinte)
3. **Tableau** : fraise au coin → **Zéro XY**
4. **Palpage** : palpeur sur la pièce, pince sur la fraise → *Contact* → **Palper Z** → retirer pince et palpeur
5. **Fichiers** → **Charger** → dans le cadre gris ? bonne profondeur ? pas d'encadré jaune ?
6. Molette réglée, défonceuse allumée → **Démarrer**
7. Fin → défonceuse éteinte → **Z en haut**

**Changer de fraise** (au `M6` ou entre deux fichiers)

1. Défonceuse **éteinte** → **Z en haut** → changer la fraise
2. **Zéro Z seulement** au palpeur, sur une partie non usinée — **jamais le zéro X/Y**
3. Retirer pince et palpeur → défonceuse allumée
4. `M6` : **Reprendre** → **Confirmer** · fichier suivant : **Charger** → **Démarrer**

**Ranger** : **Machine → Éteindre le CB1…** → confirmer → écran noir → couper le courant

**Problème** : **STOP** à l'écran, puis la défonceuse · **Danger** : **arrêt d'urgence de la machine**
