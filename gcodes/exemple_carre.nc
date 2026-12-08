(Exemple : carré 40x40 mm, 2 passes de 1 mm, à 5 mm au-dessus de l'origine pièce pour test à vide)
G21 G90
G0 Z5
G0 X0 Y0
M3 S10000
G1 Z4 F300
G1 X40 F800
G1 Y40
G1 X0
G1 Y0
G1 Z3 F300
G1 X40 F800
G1 Y40
G1 X0
G1 Y0
G0 Z10
M5
G0 X0 Y0
M30
