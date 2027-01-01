# Zonshot sur le Microsoft Store

Le workflow [Build MSIX](../.github/workflows/build-msix.yml) génère trois artifacts indépendants. Les GitHub Releases continuent à utiliser le workflow Publier. Le MSIX contient le programme de bureau `zonshot.exe`, compilé depuis `src/main.rs`. L'installateur est un programme distinct.

## Compiler sous Windows

Installer Rust avec la cible `x86_64-pc-windows-msvc`, les outils C++ de Visual Studio, PowerShell 7 et le SDK Windows 10 ou 11. Depuis la racine du dépôt, exécuter

```powershell
pwsh -NoProfile -File ./packaging/msix/build.ps1
```

Dans `dist`, récupérer `ZonShot-Setup.exe`, `ZonShot-Portable.zip` et `ZonShot.msix`. Le script compile le programme avant l'installateur, prépare les trois logos PNG et utilise MakeAppx avec la validation active. Il extrait le MSIX, vérifie l'identité, la version, la carte des blocs et les empreintes des fichiers. Il compare aussi l'exécutable portable à la compilation de référence.

Sur GitHub, ouvrir Actions, puis Build MSIX et choisir une exécution. Le bouton Run workflow permet une compilation manuelle. Les trois artifacts se trouvent en bas de la page.

## Réserver le nom et configurer l'identité

Réserver Zonshot dans Partner Center et ouvrir la page Identité du produit. Recopier les trois valeurs dans les variables du dépôt GitHub, sous Settings, Secrets and variables, Actions, Variables.

| Variable | Valeur de Partner Center |
| --- | --- |
| `ZONSHOT_MSIX_NAME` | `Package/Identity/Name` |
| `ZONSHOT_MSIX_PUBLISHER` | `Package/Identity/Publisher`, avec le préfixe `CN=` fourni |
| `ZONSHOT_MSIX_DISPLAY_NAME` | `Package/Properties/PublisherDisplayName` |

En local, définir les mêmes variables d'environnement avant la compilation. Le script refuse une configuration partielle. Sans les trois valeurs, il utilise `Zonshot.LocalTest` et `CN=Zonshot Local Test`. Cette identité est réservée aux essais. Le numéro Cargo X.Y.Z donne X.Y.Z.0 dans le manifeste.

## Tester le package

Avec l’identité locale, le script signe le MSIX avec une clé de test non exportable, exporte uniquement le certificat public dans `dist/ZonShot-Test.cer` et détruit la clé temporaire. Chaque génération crée alors un certificat différent. Lors d’un nouvel essai du même numéro de version, l’option PowerShell -TestRevision permet d’augmenter le quatrième composant du package local. Pour réutiliser un certificat de signature existant dans le magasin personnel de l’utilisateur, passer `-SigningThumbprint EMPREINTE`. Son sujet doit correspondre au Publisher.

Sur un PC de test, vérifier l’empreinte du certificat auprès de la personne qui a produit le package. Avec son accord et depuis PowerShell administrateur, installer ce seul certificat dans les personnes de confiance de la machine, vérifier le package puis l’installer.

```powershell
$cert = Import-Certificate -FilePath dist/ZonShot-Test.cer -CertStoreLocation Cert:/LocalMachine/TrustedPeople
$sig = Get-AuthenticodeSignature dist/ZonShot.msix
if ($sig.Status -ne 'Valid' -or $sig.SignerCertificate.Thumbprint -ne $cert.Thumbprint) { throw 'Signature invalide' }
Add-AppxPackage -Path (Resolve-Path dist/ZonShot.msix)
```

Une distribution grand public passe par la signature Microsoft Store après certification ou par un certificat d’éditeur reconnu par Windows. Avec l’identité Partner Center configurée, le workflow produit le package de soumission. Le workflow de test conserve uniquement le MSIX et le CER public. Aucune clé privée n’est publiée. Pour une signature CI d’éditeur, utiliser un service de signature avec identité fédérée ou un certificat éphémère chargé depuis les secrets d’un environnement protégé.

## Contrôles sur une installation MSIX

- Lancer Zonshot depuis le menu Démarrer. Vérifier la notification, l'icône près de l'horloge, F8, les raccourcis vidéo, les copies et la réouverture de la fenêtre.
- Tester le microphone avec les autorisations Windows, enregistrer une vidéo, créer un clip puis vérifier le son et la lecture. Tester aussi le démarrage automatique dans les paramètres de Windows. La tâche de démarrage est désactivée par défaut.
- Vérifier les dossiers d'images et de vidéos, les fichiers temporaires, la sauvegarde après redémarrage, les transferts et les téléchargements. Tester la mise à jour par le Store. Le programme désactive la mise à jour EXE et l'écriture du démarrage dans le registre lorsqu'il possède une identité MSIX.
- Vérifier les composants externes sur une machine propre. Le moteur OBS, le lecteur, FFmpeg, yt-dlp et le détourage ont des dépendances téléchargées à la demande. Vérifier leurs licences, leurs mises à jour et les règles de certification applicables avant soumission. Le menu contextuel de conversion de l'Explorateur est réservé à la version classique. Le menu de partage interne reste disponible.
- Exécuter le Kit de certification des applications Windows sur la version installée. Les vérifications de packaging seules ne constituent pas une certification.

## Soumettre une version gratuite

Dans Partner Center, créer une soumission, choisir le tarif Gratuit, renseigner la fiche, les captures, la politique de confidentialité et les notes destinées aux testeurs. Justifier la capacité `runFullTrust` pour le processus Win32, les raccourcis globaux et l'enregistrement. Déclarer les fonctions réseau, les composants externes et les traitements de données. Le Store signe le package fourni pendant la soumission.

Déposer le MSIX non signé avec l'identité réservée dans la section Packages. Vérifier le résultat de validation et soumettre à la certification. Pour chaque nouvelle version, augmenter la version Cargo dans les deux manifestes et actualiser Cargo.lock, puis générer un nouveau package et créer une nouvelle soumission.

[Préparation au Store](https://learn.microsoft.com/en-us/windows/apps/publish/store-readiness-checklist) · [MakeAppx](https://learn.microsoft.com/en-us/windows/msix/package/create-app-package-with-makeappx-tool) · [Signature](https://learn.microsoft.com/en-us/windows/msix/package/sign-msix-package-guide) · [Politiques du Store](https://learn.microsoft.com/en-us/windows/uwp/publish/store-policies)
