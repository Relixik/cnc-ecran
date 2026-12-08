# Construit manuel.html (puis PDF via Edge headless) à partir des captures de img/.
# Usage : python -I construire.py <dossier manuel>
import sys, html, pathlib

base = pathlib.Path(sys.argv[1])

def fig(img, legend, marks=()):
    """Capture 1024x600 avec repères numérotés (x, y en pixels de l'écran)."""
    m = "".join(
        f'<span class="mk" style="left:{x/1024*100:.2f}%;top:{y/600*100:.2f}%">{i}</span>'
        for i, (x, y) in enumerate(marks, 1)
    )
    return f'<figure><div class="shot"><img src="img/{img}.png">{m}</div><figcaption>{legend}</figcaption></figure>'

def legend(*items):
    return '<ol class="leg">' + "".join(f"<li>{t}</li>" for t in items) + "</ol>"

def step(n, title, body):
    return f'<section class="step"><h3><span class="num">{n}</span>{title}</h3>{body}</section>'

def note(t, kind="info"):
    return f'<div class="note {kind}">{t}</div>'

P = []

# --- Couverture
P.append("""
<div class="cover">
  <div class="logo">CNC</div>
  <h1>Écran de pilotage CNC</h1>
  <p class="sub">Genmitsu 4040-PRO MAX · BigTreeTech CB1 · écran tactile 7"</p>
  <p class="sub2">Manuel d'utilisation pas à pas</p>
  <img src="img/12-usinage-en-cours.png" class="coverimg">
  <div class="toc">
    <h2>Sommaire</h2>
    <ol>
      <li>Découvrir l'écran</li>
      <li>Mise en place (une seule fois)</li>
      <li>Préparer et envoyer un fichier G-code</li>
      <li>Usiner : la routine en 8 étapes</li>
      <li>Changement d'outil</li>
      <li>En cas de problème</li>
      <li>Aide-mémoire à afficher près de la machine</li>
    </ol>
  </div>
</div>
""")

# --- 1. Découvrir
P.append('<h2 class="chap">1. Découvrir l\'écran</h2>')
P.append(fig("01-tableau", "La page <b>Tableau</b>, celle que tu utilises le plus.",
             [(8, 60), (298, 14), (662, 8), (912, 8), (106, 112), (104, 352), (518, 114), (444, 258), (816, 294), (104, 513)]))
P.append(legend(
    "<b>Menu</b> : Tableau, Palpage, Fichiers, Usinage, Console, Machine.",
    "<b>Pastille d'état</b> : vert <i>Prêt</i>, bleu <i>Usinage</i>, orange <i>Pause</i>, rouge <i>Alarme</i>.",
    "<b>PRISE D'ORIGINE</b> : la machine va toucher ses fins de course. Devient <b>DÉBLOQUER</b> en cas d'alarme. Un appui sur « repère G54 › » ouvre le choix du repère.",
    "<b>STOP</b> : arrêt de l'usinage, toujours visible. La position est conservée.",
    "<b>Position pièce</b> (gros chiffres) et, en petit, la position <b>machine</b>. Un appui sur un chiffre permet de saisir une valeur ; le bouton <b>0</b> fait le zéro de cet axe.",
    "<b>ZÉRO XY / ZÉRO XYZ</b> : la position actuelle devient l'origine de ta pièce.",
    "<b>Réglages XY / Z</b> : chacun son <b>pas</b> (distance par appui ; <b>…</b> pour en saisir un autre) et sa <b>vitesse</b> ; <b>mode</b> pas à pas, ou continu tant que le doigt reste appuyé.",
    "<b>Flèches de déplacement</b> X / Y (et diagonales), Z+ / Z− à droite.",
    "<b>Aller à</b> : X0 Y0, Z0, Z tout en haut. La prise d'origine de Z seul est sur la page Machine.",
    "<b>Broche</b> : MARCHE / ARRÊT (si la carte la commande ; sinon interrupteur et molette).",
))
P.append(note("<b>Deux sortes de coordonnées.</b> La position <b>machine</b> est fixée par la prise d'origine et ne change jamais d'elle-même. "
              "La position <b>pièce</b> (le gros chiffre) se mesure depuis le <b>zéro que tu définis</b> sur ta pièce : c'est elle que le programme G-code utilise."))

# --- 2. Mise en place
P.append('<h2 class="chap">2. Mise en place (une seule fois)</h2>')
P.append(step("A", "Alimentation et branchements", """
<ul>
<li>Alimente le CB1 avec une <b>alimentation 5 V 3 A dédiée</b> — pas un chargeur de téléphone multiport (cause des coupures).</li>
<li>Écran : câble <b>HDMI</b> + câble <b>USB</b> (pour le tactile). CNC : câble <b>USB</b> vers le CB1.</li>
<li>Caméra éventuelle : à brancher <b>après</b> le démarrage du CB1, ou sur un hub USB alimenté.</li>
<li>Allume : l'écran démarre et se connecte tout seul à la CNC.</li>
</ul>"""))
P.append(step("B", "Vérifier la connexion — page Machine",
    fig("02-machine", "Page Machine.", [(108, 112), (278, 222), (474, 144), (474, 260), (474, 340)]) + legend(
    "État de la connexion.",
    "Si l'écran affiche « Plusieurs ports USB » : choisis le port puis <b>CONNECTER</b>.",
    "<b>Repère de travail</b> : laisse <b>G54</b> (sert seulement si tu veux mémoriser plusieurs zéros).",
    "<b>MODE TEST</b> : vérifie un fichier sans bouger (voir étape 6).",
    "<b>RESET</b> : redémarre le contrôleur (sort aussi du mode test). Un second appui sur <b>CONFIRMER LE RESET</b> est demandé.")))
P.append(step("C", "Lire les réglages de la machine — page Console",
    fig("03-console-reglages", "Page Console après un appui sur $$ (valeurs du simulateur).", [(360, 480), (104, 480), (104, 536), (104, 112)]) + legend(
    "<b>$$</b> affiche tous les réglages GRBL, <b>$I</b> la version du firmware.",
    "<b>SAISIR G-CODE</b> : taper n'importe quelle commande au clavier tactile.",
    "<b>MASQUER OK</b> : cache les réponses « ok » pour mieux lire le reste.",
    "Les réponses de la machine s'affichent ici. Les réglages se lisent aussi, commentés, dans <b>Machine → RÉGLAGES GRBL ($$)</b>.") + note(
    "<b>La première fois sur la vraie machine</b>, appuie sur <b>$I</b> puis <b>$$</b> et envoie-moi le résultat. Points à vérifier : "
    "<code>$22=1</code> (prise d'origine active), <code>$23</code> (sens de l'origine), <code>$130 $131 $132</code> (course ≈ 400 / 400 / 75 mm). "
    "Ne modifie pas les réglages <code>$</code> sans savoir ce qu'ils font.", "warn")))
P.append(step("D", "Régler la plaque de palpage — page Palpage",
    fig("04-palpage", "Page Palpage.", [(108, 116), (108, 182), (728, 116), (108, 516)]) + legend(
    "<b>Épaisseur de la plaque</b> : mesure-la au <b>pied à coulisse</b> et saisis-la (appui sur le champ).",
    "Descente maximale, vitesse, dégagement : les valeurs par défaut conviennent.",
    "<b>Voyant de test</b> : touche la plaque avec la pince → il doit afficher <i>Contact</i>.",
    "<b>LANCER LE PALPAGE Z</b> (utilisé à l'étape 4).") +
    fig("05-pave-epaisseur", "Le pavé numérique : tape la valeur mesurée puis VALIDER. Elle est mémorisée.", [(314, 90), (616, 502)]) +
    note("Si le voyant ne s'allume pas quand la pince touche la plaque, <b>ne lance pas</b> de palpage : la fraise descendrait dans la plaque.", "warn")))

# --- 3. Fichier
P.append('<h2 class="chap">3. Préparer et envoyer un fichier G-code</h2>')
P.append(step("1", "Dans ton logiciel de FAO (sur le PC)", """
<ul>
<li>Post-processeur <b>GRBL</b>, unités en <b>mm</b>.</li>
<li>Repère où est <b>l'origine du programme</b> : en général le <b>coin avant gauche, dessus de la pièce</b>. C'est là que tu feras le zéro sur la machine.</li>
<li>Exporte le fichier : <code>.nc</code>, <code>.gcode</code>, <code>.ngc</code>, <code>.tap</code>, <code>.gc</code> ou <code>.cnc</code>.</li>
</ul>"""))
P.append(step("2", "Envoyer le fichier sur le CB1 depuis la page web", """
<ul>
<li>Sur le PC, ouvre <b>http://adresse-du-cb1/</b> dans le navigateur (même réseau, rien à installer).</li>
<li>Onglet <b>Fichiers</b> : glisse le fichier sur la liste, ou bouton <b>Envoyer…</b>.</li>
<li>Il apparaît tout seul dans la page <b>Fichiers</b> de l'écran.</li>
</ul>""" + note("Un fichier du même nom existe déjà ? La page propose de le remplacer. Le programme chargé sur l'écran ne peut être ni remplacé, ni renommé, ni supprimé.")))

# --- 4. Routine
P.append('<h2 class="chap">4. Usiner : la routine en 8 étapes</h2>')
P.append(step("1", "Prise d'origine", """
<ul><li>Vérifie que rien ne gêne, puis appuie sur <b>PRISE D'ORIGINE</b> (en haut). La machine va en haut puis dans son coin, la pastille repasse à <b>Prêt</b>.</li>
<li>À faire <b>à chaque allumage</b>.</li></ul>""" + note(
"Sur ta 4040-PRO MAX l'origine est <b>à l'avant gauche, en haut</b> (à confirmer). Depuis ce coin, on va vers la pièce avec <b>X+</b> (droite), <b>Y+</b> (fond) et <b>Z−</b> (descendre).")))
P.append(step("2", "Brider la pièce et monter la fraise", "<p>Pièce bien à plat et bien serrée, fraise serrée dans la pince.</p>"))
P.append(step("3", "Amener la fraise sur le coin de la pièce et faire le zéro XY",
    fig("06-deplacement", "Déplacement vers la pièce (page Tableau).", [(918, 114), (618, 345), (532, 258), (728, 431), (104, 113)]) + legend(
    "Choisis le <b>pas</b> : 50 ou 10 pour approcher, puis 1 et 0.1 pour viser précisément.",
    "<b>X+</b> / X− : gauche-droite.",
    "<b>Y+</b> / Y− : avant-arrière.",
    "<b>Z−</b> pour descendre près de la pièce et bien viser le coin (puis remonte un peu).",
    "La position change ; attends la fin de chaque déplacement (pastille <i>Prêt</i>).") +
    fig("07-zero-xyz", "Après ZÉRO XY : X et Y affichent 0.000, la position machine (en petit) ne change pas.", [(104, 352), (104, 113)]) + legend(
    "<b>ZÉRO XY</b> quand la pointe est au-dessus du coin (origine de ton programme).",
    "Bouton <b>0</b> d'un seul axe, ou appui sur le chiffre pour saisir une valeur (ex. X = 3 si la fraise touche le bord et que son rayon fait 3 mm).")))
P.append(step("4", "Faire le zéro Z avec la plaque",
    """<ol class="plain">
<li>Fraise <b>au-dessus de la pièce</b>, à environ 5 à 10 mm.</li>
<li>Pose la <b>plaque sur la pièce</b>, sous la fraise, et la <b>pince sur la fraise</b>.</li>
<li>Page <b>Palpage</b> : vérifie le voyant (touche la plaque avec la pince).</li>
<li><b>LANCER LE PALPAGE Z</b> : la fraise descend lentement, touche, remonte.</li>
<li>Message <b>« Palpage réussi »</b> : le dessus de la pièce est maintenant <b>Z0</b>. L'encadré <b>Dernier palpage</b> garde le résultat.</li>
<li><b>Retire la plaque et la pince.</b></li></ol>""" +
    fig("08-palpage-reussi", "Le message en haut confirme le palpage.", [(372, 14), (108, 516)]) +
    note("Sans plaque : descends au pas de 0.1 jusqu'à pincer une feuille de papier entre fraise et pièce, puis bouton <b>0</b> de l'axe Z.")))
P.append(step("5", "Charger le programme",
    fig("09-fichiers", "Page Fichiers.", [(112, 214), (104, 530), (868, 112)]) + legend(
    "Appuie sur le fichier pour le sélectionner.",
    "<b>CHARGER</b> <i>nom du fichier</i> : l'écran passe sur la page Usinage.",
    "<b>ACTUALISER</b> si un fichier n'apparaît pas. Onglets <b>Dossier gcodes</b>, <b>Clé USB</b> et <b>Historique</b> ; badges « chargé » et « interrompu ».")))
P.append(step("6", "Vérifier le parcours avant de lancer",
    fig("10-usinage-charge", "Page Usinage, vue 3D du programme.", [(104, 112), (310, 112), (560, 112), (160, 320), (112, 566), (732, 154), (732, 316)]) + legend(
    "<b>Dessus / 3D / Face</b> : angle de vue.",
    "<b>Pivoter / Déplacer</b> : ce que fait le glissé du doigt sur la vue.",
    "<b>− / +</b> zoom, bouton cible : recadrer.",
    "Les <b>axes rouge / vert / bleu</b> marquent ton zéro (X / Y / Z).",
    "Légende : bleu = coupe, pointillés = déplacement rapide, rouge = déjà usiné. Le <b>cadre gris</b> = la course de la machine.",
    "Dimensions du programme : vérifie la taille et la <b>profondeur</b> (Z mini).",
    "<b>DÉMARRER</b>.")))
P.append(fig("11-vue-dessus", "Vue de dessus : pratique pour vérifier la position du dessin sur la pièce.", []))
P.append(note("<b>Le dessin doit être entier dans le cadre gris.</b> S'il dépasse, la machine refusera avec l'<b>erreur 15</b> : le zéro est mal placé (souvent trop près d'un bord ou tout en haut en Z).", "warn"))
P.append(note("<b>Mode test (facultatif)</b> : Machine → MODE TEST, puis le bouton devient <b>TESTER</b> sur la page Usinage. La machine lit tout le fichier sans bouger et signale les erreurs. Pour en sortir : Machine → RESET, puis CONFIRMER LE RESET."))
P.append(step("7", "Lancer et surveiller",
    """<p>Lunettes, aspiration, mains hors de la zone. <b>Allume la broche</b> (molette / interrupteur) puis <b>DÉMARRER</b>.</p>""" +
    fig("12-usinage-en-cours", "Usinage en cours.", [(205, 385), (732, 200), (732, 250), (732, 420), (790, 8), (912, 8)]) + legend(
    "La fraise (point rouge) et la partie <b>déjà usinée en rouge</b>.",
    "Pourcentage et barre de progression.",
    "Temps écoulé et temps restant estimé.",
    "<b>Corrections</b> : avance −10 / −1 / 100 / +1 / +10 %, vitesse des rapides 25 / 50 / 100 %.",
    "<b>PAUSE</b> : arrêt en douceur ; le bouton devient <b>REPRISE</b>. Pendant l'usinage, le gros bouton DÉMARRER devient lui aussi PAUSE / REPRISE.",
    "<b>STOP</b> : arrêt complet, position conservée.")))
P.append(fig("13-pause", "En pause : pastille orange et bouton REPRISE (vert).", [(298, 14), (790, 8)]))
P.append(note("<b>Danger immédiat</b> (choc, pièce qui bouge) : utilise l'<b>arrêt d'urgence de la machine</b> ou coupe son alimentation. L'écran n'est pas un arrêt d'urgence.", "danger"))
P.append(step("8", "Fin de l'usinage",
    fig("16-termine-outil", "Fin : 100 % et message « Usinage terminé ».", [(372, 14), (732, 200)]) + legend(
    "Le message indique la durée totale.",
    "Éteins la broche, puis <b>Tableau → Z EN HAUT</b> et dégage la pièce.")))

# --- 5. Changement d'outil
P.append('<h2 class="chap">5. Changement d\'outil (M6)</h2>')
P.append(fig("15-changement-outil", "Le programme demande un nouvel outil : l'usinage attend.", [(112, 168), (539, 179)]))
P.append(legend("Le bandeau orange indique l'outil demandé. La broche est arrêtée.", "<b>REPRENDRE</b> une fois l'outil changé et le zéro Z refait."))
P.append("""<ol class="plain">
<li><b>Tableau → Z EN HAUT</b>, change la fraise.</li>
<li><b>Palpage</b> : refais le <b>zéro Z</b> avec la plaque (la nouvelle fraise n'a pas la même longueur). <b>Ne refais pas le zéro X/Y.</b></li>
<li>Retire la plaque et la pince, rallume la broche si besoin, puis <b>Usinage → REPRENDRE</b>.</li></ol>""")

# --- 6. Problèmes
P.append('<h2 class="chap">6. En cas de problème</h2>')
P.append("""<table>
<tr><th>Situation</th><th>Que faire</th></tr>
<tr><td>Pastille <b>Alarme</b> (rouge)</td><td>Lis le message en haut. Souvent : fin de course touché ou arrêt brutal. <b>DÉBLOQUER</b>, puis <b>PRISE D'ORIGINE</b>.</td></tr>
<tr><td><b>Erreur 15</b> : hors des limites</td><td>Le programme sortirait de la machine. Zéro trop près d'un bord, ou Z0 fait tout en haut alors que le programme remonte (Z+5). Vérifie que le dessin est dans le cadre gris.</td></tr>
<tr><td>« Palpage : aucun contact »</td><td>Pince mal branchée, ou fraise trop haute (augmente la descente maximale ou approche la fraise).</td></tr>
<tr><td>L'écran ne se connecte pas</td><td>Câble USB de la CNC ; Machine → ACTUALISER → CONNECTER.</td></tr>
<tr><td>Le dessin sort du cadre gris</td><td>Zéro mal placé, ou origine du programme différente de celle prévue dans la FAO.</td></tr>
<tr><td>Le fichier n'apparaît pas</td><td>Envoyé depuis la page web (onglet Fichiers) ? Sinon Fichiers → ACTUALISER.</td></tr>
<tr><td>Le CB1 s'éteint tout seul</td><td>Alimentation : utilise une alimentation 5 V 3 A dédiée, rien d'autre sur le même chargeur.</td></tr>
</table>""")
P.append("""<p class="small"><b>Macros</b> : <b>Tableau → MACROS…</b>. Elles se modifient depuis la page web (panneau Macros →
<b>Modifier les macros…</b>) ou dans <code>~/.config/cnc-ecran/macros.txt</code> sur le CB1, une par ligne :
<code>Nom | commande ; commande</code>. Exemples fournis : <i>Parking</i>, <i>Au-dessus du zéro</i>.</p>
<p class="small"><b>Page web, au clavier</b> : <b>Espace</b> = pause / reprise, <b>Échap</b> = STOP pendant un usinage ou un déplacement.</p>""")

# --- 7. Aide-mémoire
P.append("""<div class="memo">
<h2>Aide-mémoire</h2>
<ol>
<li><span>Allumer</span> → <b>PRISE D'ORIGINE</b></li>
<li><span>Brider</span> la pièce, monter la fraise</li>
<li><span>Tableau</span> X+ / Y+ jusqu'au coin → <b>ZÉRO XY</b></li>
<li><span>Palpage</span> plaque + pince → <b>LANCER</b> → retirer plaque et pince</li>
<li><span>Fichiers</span> → <b>CHARGER</b></li>
<li><span>Usinage</span> dessin dans le cadre gris ? bonne profondeur ?</li>
<li><span>Broche</span> ON → <b>DÉMARRER</b></li>
<li><span>Fin</span> broche OFF → <b>Z EN HAUT</b></li>
<li><span>Ranger</span> Machine → <b>ÉTEINDRE LE CB1</b> → confirmer, attendre l'écran noir, couper le courant</li>
</ol>
<p class="stop">Problème : <b>STOP</b> à l'écran — Danger : <b>arrêt d'urgence de la machine</b></p>
</div>""")

CSS = """
@page { size: A4; margin: 14mm 14mm 16mm 14mm; }
* { box-sizing: border-box; }
body { font-family: 'Segoe UI', Roboto, Arial, sans-serif; color: #222; font-size: 10.5pt; line-height: 1.45; }
h1 { font-size: 30pt; margin: 6mm 0 2mm; }
h2.chap { break-before: page; background: #1e1e1e; color: #fff; padding: 6px 12px; border-left: 6px solid #d41216; font-size: 16pt; margin: 0 0 4mm; }
h3 { font-size: 12.5pt; margin: 4mm 0 2mm; display: flex; align-items: center; gap: 8px; }
.num { background: #d41216; color: #fff; border-radius: 50%; width: 24px; height: 24px; display: inline-flex; align-items: center; justify-content: center; font-size: 11pt; flex: none; }
.step { break-inside: auto; }
figure { margin: 2mm 0 2mm; break-inside: avoid; break-after: avoid; }
h3 { break-after: avoid; }
.memo { break-before: page; }
.shot { position: relative; border-radius: 4px; overflow: hidden; border: 1px solid #333; }
.shot img { width: 100%; display: block; }
.mk { position: absolute; transform: translate(-35%, -35%); background: #ffd600; color: #000; font-weight: 700; font-size: 9.5pt;
      width: 20px; height: 20px; border-radius: 50%; display: flex; align-items: center; justify-content: center; border: 2px solid #000; box-shadow: 0 0 0 2px #ffd60088; }
figcaption { font-size: 9pt; color: #555; margin-top: 1mm; font-style: italic; }
ol.leg { margin: 1mm 0 3mm; padding-left: 0; list-style: none; counter-reset: l; }
ol.leg li { counter-increment: l; margin: 1mm 0; padding-left: 28px; position: relative; break-inside: avoid; }
ol.leg li::before { content: counter(l); position: absolute; left: 0; top: 0; background: #ffd600; border: 2px solid #000; border-radius: 50%; width: 18px; height: 18px;
      font-weight: 700; font-size: 8.5pt; display: flex; align-items: center; justify-content: center; }
ol.plain li { margin: 1mm 0; }
.note { border-left: 5px solid #1e88e5; background: #e8f1fb; padding: 6px 10px; margin: 3mm 0; border-radius: 3px; break-inside: avoid; }
.note.warn { border-color: #fb8c00; background: #fff3e0; }
.note.danger { border-color: #d41216; background: #fdecea; }
code { background: #eee; padding: 0 3px; border-radius: 3px; font-size: 9.5pt; }
table { border-collapse: collapse; width: 100%; font-size: 9.8pt; }
th, td { border: 1px solid #ccc; padding: 5px 7px; vertical-align: top; text-align: left; }
th { background: #272727; color: #fff; }
.small { font-size: 9.5pt; color: #444; margin-top: 4mm; }
.pb { break-after: page; }
.cover { text-align: center; padding-top: 10mm; }
.cover .logo { display: inline-block; background: #d41216; color: #fff; font-weight: 800; font-size: 22pt; padding: 6px 18px; border-radius: 6px; }
.cover .sub { color: #555; font-size: 12pt; margin: 0; }
.cover .sub2 { font-size: 14pt; margin: 2mm 0 6mm; }
.coverimg { width: 100%; border-radius: 6px; border: 1px solid #333; }
.toc { text-align: left; margin: 8mm auto 0; width: 70%; }
.toc h2 { font-size: 13pt; border-bottom: 2px solid #d41216; }
.memo { border: 3px solid #d41216; border-radius: 8px; padding: 8mm 10mm; margin-top: 10mm; }
.memo h2 { margin-top: 0; font-size: 24pt; color: #d41216; }
.memo ol { font-size: 15pt; line-height: 1.9; padding-left: 8mm; }
.memo ol span { display: inline-block; min-width: 34mm; color: #555; }
.memo .stop { font-size: 13pt; margin-top: 6mm; background: #fdecea; padding: 8px 12px; border-radius: 4px; }
"""

doc = f"""<!doctype html><html lang="fr"><head><meta charset="utf-8"><title>Manuel écran CNC</title><style>{CSS}</style></head>
<body>{''.join(P)}</body></html>"""
(base / "manuel.html").write_text(doc, encoding="utf-8")
print("ok")
