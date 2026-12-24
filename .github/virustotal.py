#!/usr/bin/env python3
"""Envoie les programmes d'une version à VirusTotal avant sa publication, puis écrit le badge, la carte et les notes.

Usage : virustotal.py VERSION DOSSIER_SORTIE fichier.exe [fichier.exe ...]
Une seule détection, ou trop peu d'antivirus qui répondent : le code de sortie est 1 et la version ne sort pas.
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
# En dessous, le résultat ne prouve rien.
MINIMUM = 50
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
    return "#08c9e8" if n == 0 else "#ffb72b" if n <= 3 else "#ff4d5e"


def phrase(n, total):
    return f"Aucune détection sur {total} antivirus" if n == 0 else f"{n} détection{'s' if n > 1 else ''} sur {total} antivirus"


def carte(version, resultats, date):
    r = resultats[0]
    teinte = couleur(r["n"])
    tour = 2 * 3.14159265 * 38
    plein = tour * (r["total"] - r["n"]) / max(r["total"], 1)
    signe = '<path d="M50 74l12 12 22-24"/>' if r["n"] == 0 else '<path d="M67 56v20"/><path d="M67 88v.5"/>'
    autres = "   ".join(f"{x['nom_court']} : {x['n']} / {x['total']}" for x in resultats)
    return f"""<svg xmlns="http://www.w3.org/2000/svg" width="760" height="150" viewBox="0 0 760 150" role="img" aria-label="VirusTotal, Zonshot {version} : {phrase(r['n'], r['total'])}">
<defs><linearGradient id="f" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="#2a1a5e"/><stop offset="1" stop-color="#0f172a"/></linearGradient></defs>
<rect x="1" y="1" width="758" height="148" rx="20" fill="url(#f)" stroke="#8b2cf5" stroke-opacity=".6"/>
<g fill="none" stroke="{teinte}" stroke-width="6" stroke-linecap="round" stroke-linejoin="round"><path d="M67 28l34 12v28c0 24-14 40-34 50-20-10-34-26-34-50V40z" fill="{teinte}" fill-opacity=".12"/>{signe}</g>
<g font-family="'Segoe UI',system-ui,-apple-system,Roboto,Helvetica,Arial,sans-serif">
<text x="132" y="49" fill="#a9b4cc" font-size="15" font-weight="600">VirusTotal, Zonshot {version}</text>
<text x="132" y="82" fill="#ffffff" font-size="25" font-weight="700">{phrase(r['n'], r['total'])}</text>
<text x="132" y="112" fill="#a9b4cc" font-size="14" xml:space="preserve">{autres}   Analyse du {date}</text>
<circle cx="686" cy="75" r="38" fill="none" stroke="#ff4d5e" stroke-opacity="{'.9' if r['n'] else '.15'}" stroke-width="8"/>
<circle cx="686" cy="75" r="38" fill="none" stroke="{teinte}" stroke-width="8" stroke-dasharray="{plein:.1f} {tour:.1f}" transform="rotate(-90 686 75)"/>
<text x="686" y="78" fill="#ffffff" font-size="24" font-weight="700" text-anchor="middle">{r['n']}</text>
<text x="686" y="94" fill="#a9b4cc" font-size="12" text-anchor="middle">sur {r['total']}</text>
</g></svg>
"""


def main():
    if not os.environ.get("VT_API_KEY", "").strip():
        sys.exit("::error::Secret VT_API_KEY absent. Sans contrôle VirusTotal, rien n'est publié.")
    version, sortie, *noms = sys.argv[1:]
    sortie = pathlib.Path(sortie)
    sortie.mkdir(parents=True, exist_ok=True)
    fichiers = sorted(map(pathlib.Path, noms), key=lambda f: "Installateur" not in f.name)
    # Tous les envois d'abord : VirusTotal travaille en parallèle.
    envois = [(f, envoyer(f)) for f in fichiers]
    resultats = []
    for f, identifiant in envois:
        print(f"Analyse de {f.name}")
        a = attendre(identifiant)
        s = a["stats"]
        n = s.get("malicious", 0) + s.get("suspicious", 0)
        total = n + s.get("undetected", 0) + s.get("harmless", 0)
        if not total:
            sys.exit("::error::VirusTotal n'a renvoyé aucun résultat.")
        for moteur, d in sorted(a.get("results", {}).items()):
            if d.get("category") in ("malicious", "suspicious"):
                print(f"::warning::{f.name}, {moteur} : {d.get('result')}")
        sha = hashlib.sha256(f.read_bytes()).hexdigest()
        resultats.append({
            "fichier": f.name, "n": n, "total": total,
            "nom_court": "Installateur" if "Installateur" in f.name else "Sans installation",
            "url": f"https://www.virustotal.com/gui/file/{sha}",
        })
        print(f"  {phrase(n, total)}")

    j = datetime.datetime.now(datetime.timezone.utc)
    date = f"{'1er' if j.day == 1 else j.day} {MOIS[j.month - 1]} {j.year}"
    r = resultats[0]
    (sortie / "carte.svg").write_text(carte(version, resultats, date), encoding="utf-8")
    (sortie / "badge.json").write_text(json.dumps({
        "schemaVersion": 1, "label": "VirusTotal", "message": f"{r['n']} / {r['total']}",
        "color": "2ea88a" if r["n"] == 0 else couleur(r["n"]).lstrip("#"), "namedLogo": "virustotal", "logoColor": "white",
    }), encoding="utf-8")
    (sortie / "README.md").write_text(f"# Analyse VirusTotal de Zonshot {version}\n\n[![VirusTotal](carte.svg)]({r['url']})\n", encoding="utf-8")
    lignes = [f"| {x['nom_court']} | {phrase(x['n'], x['total'])} | [Voir le rapport]({x['url']}) |" for x in resultats]
    notes = ["<!-- virustotal -->", f"### 🛡️ Analyse VirusTotal du {date}", "| Fichier | Résultat | Détails |", "| --- | --- | --- |", *lignes]
    (sortie / "notes.md").write_text("\n".join(notes) + "\n", encoding="utf-8")
    if os.environ.get("GITHUB_OUTPUT"):
        with open(os.environ["GITHUB_OUTPUT"], "a", encoding="utf-8") as g:
            g.write(f"url={r['url']}\n")
    if any(x["n"] for x in resultats):
        sys.exit("::error::VirusTotal signale une détection. La version n'est pas publiée.")
    if any(x["total"] < MINIMUM for x in resultats):
        sys.exit("::error::Trop peu d'antivirus ont répondu. La version n'est pas publiée.")


if __name__ == "__main__":
    main()
