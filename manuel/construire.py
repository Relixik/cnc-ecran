# Construit manuel.html à partir de MANUEL.md (seule source du texte), puis le PDF via Edge headless.
# Usage : python -I construire.py <dossier manuel>
# PDF   : msedge --headless --print-to-pdf=Manuel-ecran-CNC.pdf --no-pdf-header-footer manuel.html
#
# Markdown reconnu : titres #, ##, ###, paragraphes, listes (- et 1., imbriquées par indentation), tableaux,
# citations > (encadrés), **gras**, *italique*, `code`. Une image ![légende](img/x.png) suivie de
# <!-- repères: x,y x,y --> (ou <!-- repères 1609x1221: ... --> pour une capture d'une autre taille) reçoit des
# pastilles numérotées ; la liste numérotée qui la suit devient sa légende.
import html, pathlib, re, sys

base = pathlib.Path(sys.argv[1])
lines = (base / "MANUEL.md").read_text(encoding="utf-8").splitlines()


def inline(t):
    codes = []

    def keep(m):
        codes.append(f"<code>{html.escape(m.group(1))}</code>")
        return f"\x00{len(codes) - 1}\x00"

    t = html.escape(re.sub(r"`([^`]*)`", keep, t), quote=False)
    t = re.sub(r"\*\*(.+?)\*\*", r"<b>\1</b>", t)
    t = re.sub(r"(?<![\w*])\*(?!\s)(.+?)(?<!\s)\*(?![\w*])", r"<i>\1</i>", t)
    return re.sub(r"\x00(\d+)\x00", lambda m: codes[int(m.group(1))], t)


ITEM = re.compile(r"^( *)(- |\d+\. )(.*)$")


def parse_list(i, indent, cls=""):
    """Liste à partir de la ligne i, au retrait donné. Rend (html, ligne suivante)."""
    ordered = ITEM.match(lines[i]).group(2) != "- "
    items = []
    while i < len(lines):
        m = ITEM.match(lines[i])
        if not m or len(m.group(1)) != indent:
            if m and len(m.group(1)) > indent and items:
                sub, i = parse_list(i, len(m.group(1)))
                items[-1][1] += sub
                continue
            if lines[i].startswith(" " * (indent + 2)) and lines[i].strip() and items:
                items[-1][0] += " " + lines[i].strip()
                i += 1
                continue
            break
        items.append([m.group(3), ""])
        i += 1
    tag = "ol" if ordered else "ul"
    c = f' class="{cls}"' if cls else ""
    return f"<{tag}{c}>" + "".join(f"<li>{inline(t)}{sub}</li>" for t, sub in items) + f"</{tag}>", i


def table(rows):
    cells = [[c.strip() for c in r.strip().strip("|").split("|")] for r in rows]
    head, body = cells[0], cells[2:]
    h = "".join(f"<th>{inline(c)}</th>" for c in head)
    b = "".join("<tr>" + "".join(f"<td>{inline(c)}</td>" for c in r) + "</tr>" for r in body)
    return f"<table><thead><tr>{h}</tr></thead><tbody>{b}</tbody></table>"


def figure(legend, src, marks_line):
    wide, high, marks = 1024, 600, []
    m = re.match(r"<!-- repères(?: (\d+)x(\d+))?:(.*)-->", marks_line or "")
    if m:
        if m.group(1):
            wide, high = int(m.group(1)), int(m.group(2))
        marks = [tuple(map(int, p.split(","))) for p in m.group(3).split()]
    mk = "".join(
        f'<span class="mk" style="left:{x / wide * 100:.2f}%;top:{y / high * 100:.2f}%">{n}</span>'
        for n, (x, y) in enumerate(marks, 1)
    )
    return f'<figure><div class="shot"><img src="{src}">{mk}</div><figcaption>{inline(legend)}</figcaption></figure>', bool(marks)


title, intro, toc, body = "", [], [], []
i, in_memo, para, after_marked_fig = 0, False, [], False


def flush():
    if para:
        body.append(f"<p>{inline(' '.join(para))}</p>")
        para.clear()


while i < len(lines):
    line = lines[i]
    s = line.strip()
    if not s or s == "---":
        flush()
        i += 1
        continue
    if s.startswith("#"):
        flush()
        level = len(s) - len(s.lstrip("#"))
        text = s[level:].strip()
        if level == 1 and not title:
            title = text
        elif level == 1:
            if in_memo:
                body.append("</div>")
                in_memo = False
            toc.append((1, text))
            body.append(f'<h1 class="part">{inline(text)}</h1>')
        elif level == 2:
            if in_memo:
                body.append("</div>")
                in_memo = False
            toc.append((2, text))
            if "Aide-mémoire" in text:
                body.append('<div class="memo">')
                in_memo = True
            body.append(f'<h2 class="chap">{inline(text)}</h2>')
        else:
            body.append(f"<h3>{inline(text)}</h3>")
        after_marked_fig = False
        i += 1
        continue
    m = re.match(r"!\[(.*)\]\((.*)\)$", s)
    if m:
        flush()
        nxt = lines[i + 1].strip() if i + 1 < len(lines) else ""
        marks = nxt if nxt.startswith("<!--") else None
        fig, after_marked_fig = figure(m.group(1), m.group(2), marks)
        body.append(fig)
        i += 2 if marks else 1
        continue
    if ITEM.match(line):
        flush()
        cls = "leg" if after_marked_fig else ""
        lst, i = parse_list(i, len(ITEM.match(line).group(1)), cls)
        body.append(lst)
        after_marked_fig = False
        continue
    if s.startswith("|"):
        flush()
        rows = []
        while i < len(lines) and lines[i].strip().startswith("|"):
            rows.append(lines[i])
            i += 1
        body.append(table(rows))
        continue
    if s.startswith(">"):
        flush()
        quote = []
        while i < len(lines) and lines[i].strip().startswith(">"):
            quote.append(lines[i].strip()[1:].strip())
            i += 1
        text = " ".join(q for q in quote if q)
        kind = "danger" if "Sécurité" in text else "warn" if re.search(r"\bpas\*\*|\bNe ", text) else ""
        body.append(f'<div class="note {kind}">{inline(text)}</div>')
        continue
    after_marked_fig = False
    para.append(s)
    i += 1
flush()
if in_memo:
    body.append("</div>")

# Couverture : le titre, l'introduction (texte avant la première partie) et le sommaire.
first_part = next(k for k, b in enumerate(body) if b.startswith('<h1 class="part">'))
intro, body = body[:first_part], body[first_part:]
toc_html = "".join(
    f'<li class="t{lvl}">{inline(t)}</li>' for lvl, t in toc
)
cover = f"""<div class="cover">
  <div class="logo">CNC</div>
  <h1>{inline(title)}</h1>
  <p class="sub">Genmitsu 4040-PRO MAX · BigTreeTech CB1 · écran tactile 7"</p>
  <img src="img/12-usinage-en-cours.png" class="coverimg">
</div>
<div class="toc"><h2>Sommaire</h2><ul>{toc_html}</ul></div>
<div class="intro">{''.join(intro)}</div>"""

# Même identité que l'écran (DESIGN.md) : Barlow, graphite, jaune de signalisation, rouge réservé à STOP et au danger.
CSS = """
@font-face { font-family: "Barlow Semi Condensed"; src: url(../ui/fonts/BarlowSemiCondensed-Medium.ttf); font-weight: 500; }
@font-face { font-family: "Barlow Semi Condensed"; src: url(../ui/fonts/BarlowSemiCondensed-Bold.ttf); font-weight: 700; }
@page { size: A4; margin: 14mm 14mm 16mm 14mm; }
* { box-sizing: border-box; }
body { font-family: "Barlow Semi Condensed", "Arial Narrow", sans-serif; font-weight: 500; color: #16181a; font-size: 11pt; line-height: 1.4; }
b, strong, h1, h2, h3, th { font-weight: 700; }
h1 { font-size: 26pt; margin: 6mm 0 2mm; }
h1.part { break-before: page; font-size: 24pt; border-bottom: 6px solid #f5c400; padding-bottom: 2mm; margin: 0 0 5mm; }
h2.chap { background: #16181a; color: #f2f2ee; padding: 6px 12px; border-bottom: 4px solid #f5c400; font-size: 16pt; margin: 7mm 0 3mm; border-radius: 2px; break-after: avoid; }
h1.part + h2.chap { margin-top: 0; }
h3 { font-size: 13pt; margin: 5mm 0 2mm; border-left: 5px solid #f5c400; padding-left: 8px; break-after: avoid; }
p { margin: 1.5mm 0; }
ul, ol { margin: 1.5mm 0; padding-left: 7mm; }
li { margin: 0.8mm 0; }
figure { margin: 3mm 0 1mm; break-inside: avoid; break-after: avoid; }
.shot { position: relative; border-radius: 2px; overflow: hidden; border: 1px solid #3a4047; }
.shot img { width: 100%; display: block; }
.mk { position: absolute; transform: translate(-50%, -50%); background: #f5c400; color: #16181a; font-weight: 700; font-size: 9.5pt;
      width: 20px; height: 20px; border-radius: 50%; display: flex; align-items: center; justify-content: center; border: 2px solid #16181a; }
figcaption { font-size: 9.5pt; color: #50565c; margin-top: 1mm; }
ol.leg { margin: 1mm 0 3mm; padding-left: 0; list-style: none; counter-reset: l; columns: 2; column-gap: 6mm; }
ol.leg li { counter-increment: l; margin: 0 0 1mm; padding-left: 26px; position: relative; break-inside: avoid; }
ol.leg li::before { content: counter(l); position: absolute; left: 0; top: 0; background: #f5c400; border: 2px solid #16181a; border-radius: 50%; width: 18px; height: 18px;
      font-weight: 700; font-size: 8.5pt; display: flex; align-items: center; justify-content: center; }
.note { border: 1px solid #1d5fbf; background: #eef4fc; padding: 6px 10px; margin: 3mm 0; border-radius: 2px; break-inside: avoid; }
.note.warn { border-color: #c99f00; background: #fff8d6; }
.note.danger { border: 2px solid #d7261e; background: #fdecea; }
code { background: #eceee9; padding: 0 3px; border-radius: 2px; font-size: 9.5pt; }
table { border-collapse: collapse; width: 100%; font-size: 10.5pt; margin: 2mm 0 3mm; }
tr { break-inside: avoid; }
thead { display: table-header-group; break-after: avoid; }
th, td { border: 1px solid #c8ccd0; padding: 4px 7px; vertical-align: top; text-align: left; }
th { background: #16181a; color: #f2f2ee; }
.cover { text-align: center; padding-top: 10mm; }
.cover .logo { display: inline-block; background: #16181a; color: #f2f2ee; font-weight: 700; font-size: 22pt; padding: 6px 18px; border-radius: 2px; border-bottom: 4px solid #f5c400; }
.cover .sub { color: #50565c; font-size: 12pt; margin: 0 0 6mm; }
.coverimg { width: 100%; border-radius: 2px; border: 1px solid #3a4047; }
.toc { break-before: page; }
.toc h2 { font-size: 18pt; border-bottom: 4px solid #f5c400; display: inline-block; margin: 0 0 3mm; }
.toc ul { list-style: none; padding: 0; columns: 2; column-gap: 8mm; }
.toc li.t1 { font-weight: 700; font-size: 12.5pt; margin-top: 3mm; break-after: avoid; }
.toc li.t2 { padding-left: 4mm; }
.intro { margin-top: 6mm; }
.memo { break-before: page; border: 3px solid #16181a; border-radius: 2px; padding: 6mm 9mm; }
.memo h2.chap { margin-top: 0; font-size: 22pt; }
.memo ol { font-size: 13.5pt; line-height: 1.6; }
.memo p { font-size: 13pt; margin-top: 4mm; }
"""

doc = f"""<!doctype html><html lang="fr"><head><meta charset="utf-8"><title>{html.escape(title)}</title><style>{CSS}</style></head>
<body>{cover}{''.join(body)}</body></html>"""
(base / "manuel.html").write_text(doc, encoding="utf-8")
print("ok")
