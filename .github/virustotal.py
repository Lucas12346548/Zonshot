#!/usr/bin/env python3
"""Envoie les programmes d'une version à VirusTotal, attend les résultats, puis écrit le badge, la carte et les notes.

Usage : virustotal.py [--bloquer] VERSION DOSSIER_SORTIE "Nom=fichier.exe" ["Nom=fichier.exe" ...]
Le premier fichier est celui que montrent la carte et le badge.
Avec --bloquer, une seule détection fait échouer le flux : la version n'est pas publiée.
La clé vient de la variable VT_API_KEY (secret du dépôt GitHub). Elle n'est jamais affichée.
"""
import datetime
import hashlib
import json
import os
import pathlib
import sys
import time
import urllib.error
import urllib.request
import uuid

API = os.environ.get("VT_API", "https://www.virustotal.com/api/v3")
# Le compte gratuit permet 4 requêtes par minute.
PAUSE = float(os.environ.get("VT_PAUSE", "16"))
LIMITE = 20 * 60
# En dessous, VirusTotal n'a pas fini son travail : on ne conclut rien.
MINIMUM = 40
NOM = os.environ.get("NOM", "Logiciel")
FOND1 = os.environ.get("FOND1", "#12305c")
FOND2 = os.environ.get("FOND2", "#081326")
MOIS = "janvier février mars avril mai juin juillet août septembre octobre novembre décembre".split()
dernier = 0.0


def appeler(chemin, corps=None, entetes=None):
    global dernier
    for essai in range(6):
        time.sleep(max(0, dernier + PAUSE - time.monotonic()))
        dernier = time.monotonic()
        requete = urllib.request.Request(API + chemin, corps, {"x-apikey": os.environ["VT_API_KEY"].strip(), **(entetes or {})})
        try:
            with urllib.request.urlopen(requete, timeout=120) as r:
                return json.load(r)
        except urllib.error.HTTPError as e:
            print(f"VirusTotal répond {e.code}")
            if e.code in (401, 403):
                sys.exit("::error::VirusTotal refuse la clé. Vérifie le secret VT_API_KEY.")
            if e.code != 429 and e.code < 500:
                raise
        except urllib.error.URLError as e:
            print(f"VirusTotal injoignable : {e.reason}")
        time.sleep(PAUSE * (essai + 1))
    sys.exit("::error::VirusTotal ne répond pas.")


def envoyer(fichier):
    limite = uuid.uuid4().hex
    corps = (
        f'--{limite}\r\nContent-Disposition: form-data; name="file"; filename="{fichier.name}"\r\n'
        "Content-Type: application/octet-stream\r\n\r\n"
    ).encode() + fichier.read_bytes() + f"\r\n--{limite}--\r\n".encode()
    r = appeler("/files", corps, {"Content-Type": f"multipart/form-data; boundary={limite}"})
    return r["data"]["id"]


def attendre(identifiant):
    debut = time.monotonic()
    while time.monotonic() - debut < LIMITE:
        a = appeler(f"/analyses/{identifiant}")["data"]["attributes"]
        if a["status"] == "completed":
            return a
        print(f"  {a['status']}")
    sys.exit("::error::L'analyse VirusTotal est trop longue.")


def couleur(n):
    return "#a4eed8" if n == 0 else "#ff9150" if n <= 3 else "#ff6b5e"


def phrase(n, total):
    return f"Aucune détection sur {total} antivirus" if n == 0 else f"{n} détection{'s' if n > 1 else ''} sur {total} antivirus"


def carte(version, resultats, date):
    r = resultats[0]
    teinte = couleur(r["n"])
    tour = 2 * 3.14159265 * 38
    plein = tour * (r["total"] - r["n"]) / max(r["total"], 1)
    signe = '<path d="M50 74l12 12 22-24"/>' if r["n"] == 0 else '<path d="M67 56v20"/><path d="M67 88v.5"/>'
    autres = "   ".join(f"{x['nom']} : {x['n']} / {x['total']}" for x in resultats)
    return f"""<svg xmlns="http://www.w3.org/2000/svg" width="760" height="150" viewBox="0 0 760 150" role="img" aria-label="VirusTotal, {NOM} {version} : {phrase(r['n'], r['total'])}">
<defs><linearGradient id="f" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="{FOND1}"/><stop offset="1" stop-color="{FOND2}"/></linearGradient></defs>
<rect x="1" y="1" width="758" height="148" rx="20" fill="url(#f)" stroke="#7f9cc4" stroke-opacity=".45"/>
<g fill="none" stroke="{teinte}" stroke-width="6" stroke-linecap="round" stroke-linejoin="round"><path d="M67 28l34 12v28c0 24-14 40-34 50-20-10-34-26-34-50V40z" fill="{teinte}" fill-opacity=".12"/>{signe}</g>
<g font-family="'Segoe UI',system-ui,-apple-system,Roboto,Helvetica,Arial,sans-serif">
<text x="132" y="49" fill="#a9bcd8" font-size="15" font-weight="600">VirusTotal, {NOM} {version}</text>
<text x="132" y="82" fill="#ffffff" font-size="25" font-weight="700">{phrase(r['n'], r['total'])}</text>
<text x="132" y="112" fill="#a9bcd8" font-size="14" xml:space="preserve">{autres}   Analyse du {date}</text>
<circle cx="686" cy="75" r="38" fill="none" stroke="#ff6b5e" stroke-opacity="{'.9' if r['n'] else '.15'}" stroke-width="8"/>
<circle cx="686" cy="75" r="38" fill="none" stroke="{teinte}" stroke-width="8" stroke-dasharray="{plein:.1f} {tour:.1f}" transform="rotate(-90 686 75)"/>
<text x="686" y="78" fill="#ffffff" font-size="24" font-weight="700" text-anchor="middle">{r['n']}</text>
<text x="686" y="94" fill="#a9bcd8" font-size="12" text-anchor="middle">sur {r['total']}</text>
</g></svg>
"""


def main():
    arguments = sys.argv[1:]
    bloquer = "--bloquer" in arguments
    version, sortie, *liste = [a for a in arguments if a != "--bloquer"]
    sortie = pathlib.Path(sortie)
    sortie.mkdir(parents=True, exist_ok=True)
    fichiers = [(nom, pathlib.Path(chemin)) for nom, _, chemin in (a.partition("=") for a in liste)]
    if not fichiers:
        sys.exit("::error::Aucun fichier à analyser.")
    # Tous les envois d'abord : VirusTotal travaille en parallèle.
    envois = [(nom, f, envoyer(f)) for nom, f in fichiers]
    resultats, trouves = [], []
    for nom, f, identifiant in envois:
        print(f"Analyse de {f.name}")
        a = attendre(identifiant)
        s = a["stats"]
        n = s.get("malicious", 0) + s.get("suspicious", 0)
        total = n + s.get("undetected", 0) + s.get("harmless", 0)
        if total < MINIMUM:
            sys.exit(f"::error::VirusTotal n'a que {total} résultats pour {f.name} : relance le flux.")
        for moteur, d in sorted(a.get("results", {}).items()):
            if d.get("category") in ("malicious", "suspicious"):
                trouves.append(f"{f.name} : {moteur} ({d.get('result')})")
        sha = hashlib.sha256(f.read_bytes()).hexdigest()
        resultats.append({"nom": nom, "n": n, "total": total, "url": f"https://www.virustotal.com/gui/file/{sha}"})
        print(f"  {phrase(n, total)} : {resultats[-1]['url']}")

    j = datetime.datetime.now(datetime.timezone.utc)
    date = f"{'1er' if j.day == 1 else j.day} {MOIS[j.month - 1]} {j.year}"
    # La carte montre le moins bon résultat : un fichier propre ne cache pas un fichier signalé.
    montres = sorted(resultats, key=lambda x: -x["n"])
    r = montres[0]
    (sortie / "carte.svg").write_text(carte(version, montres, date), encoding="utf-8")
    (sortie / "badge.json").write_text(json.dumps({
        "schemaVersion": 1, "label": "VirusTotal", "message": f"{r['n']} / {r['total']}",
        "color": "2ea88a" if r["n"] == 0 else couleur(r["n"]).lstrip("#"), "namedLogo": "virustotal", "logoColor": "white",
    }), encoding="utf-8")
    (sortie / "README.md").write_text(f"# Analyse VirusTotal de {NOM} {version}\n\n[![VirusTotal](carte.svg)]({r['url']})\n", encoding="utf-8")
    lignes = [f"| {x['nom']} | {phrase(x['n'], x['total'])} | [Voir le rapport]({x['url']}) |" for x in resultats]
    notes = ["<!-- virustotal -->", f"### 🛡️ Analyse VirusTotal du {date}", "| Fichier | Résultat | Détails |", "| --- | --- | --- |", *lignes]
    (sortie / "notes.md").write_text("\n".join(notes) + "\n", encoding="utf-8")
    if os.environ.get("GITHUB_OUTPUT"):
        with open(os.environ["GITHUB_OUTPUT"], "a", encoding="utf-8") as g:
            g.write(f"url={r['url']}\n")

    for t in trouves:
        print(f"  {t}")
    if bloquer and trouves:
        sys.exit(f"::error::Version {version} non publiée : {' ; '.join(trouves)}")


if __name__ == "__main__":
    main()
