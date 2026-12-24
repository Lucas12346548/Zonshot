#!/bin/sh
# Met la carte et le badge VirusTotal dans la branche "virustotal" : un seul commit, main reste propre.
# Usage : carte.sh DOSSIER_RESULTAT VERSION
set -e
cd "$1"
rm -f notes.md
git init -q -b virustotal
git config user.name "github-actions[bot]"
git config user.email "41898282+github-actions[bot]@users.noreply.github.com"
git add -A
git commit -qm "Analyse VirusTotal de $2"
git push -qf "https://x-access-token:$GH_TOKEN@github.com/$GITHUB_REPOSITORY" virustotal
