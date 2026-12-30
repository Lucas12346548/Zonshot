![Zonshot](images/banniere.png)

# Zonshot

<p align="center"><b>Un logiciel Windows libre et léger pour capturer une zone de l'écran, en image ou en GIF, la retoucher et la partager avec un lien.</b></p>

<p align="center">
<a href="https://github.com/Lucas12346548/Zonshot/releases/latest"><img src="https://img.shields.io/github/v/release/Lucas12346548/Zonshot?label=version&color=0a84ff" alt="Dernière version"></a>
<a href="https://github.com/Lucas12346548/Zonshot/releases"><img src="https://img.shields.io/github/downloads/Lucas12346548/Zonshot/total?label=t%C3%A9l%C3%A9chargements&color=0a84ff" alt="Nombre de téléchargements"></a>
<img src="https://img.shields.io/badge/Windows-10%20et%2011%2C%2064%20bits-0a84ff" alt="Windows 10 et 11, 64 bits">
<a href="LICENSE"><img src="https://img.shields.io/badge/licence-MIT-0a84ff" alt="Licence MIT"></a>
</p>

<p align="center"><a href="https://github.com/Lucas12346548/Zonshot/releases/latest"><img src="https://img.shields.io/badge/T%C3%A9l%C3%A9charger%20pour%20Windows-0a84ff?style=for-the-badge" height="46" alt="Télécharger pour Windows"></a></p>

<p align="center"><a href="#installer">Installer</a> · <a href="#capturer-une-image">Capturer</a> · <a href="#filmer-un-gif">GIF</a> · <a href="#vidéo-et-replay">Vidéo</a> · <a href="#éditeur">Éditeur</a> · <a href="#questions">Questions</a></p>

Appuie sur F8, dessine la zone, relâche. L'image est enregistrée et copiée, prête à coller. Aucun compte, aucune publicité, aucune télémétrie.

![Une capture avec F8, puis une flèche ajoutée dans l'éditeur](images/demo.gif)

## Télécharger

**[Télécharger Zonshot, dernière version](https://github.com/Lucas12346548/Zonshot/releases/latest)**

Windows 10 ou 11, 64 bits. La version est écrite dans le nom du fichier. Prends celui qui finit par `Installateur.exe` pour l'installer. Celui qui finit par `sans-installation.exe` marche tout seul.

## Sommaire

[Ce que fait le logiciel](#ce-que-fait-le-logiciel), [Installer](#installer), [Capturer](#capturer-une-image), [GIF](#filmer-un-gif), [Vidéo et replay](#vidéo-et-replay), [YouTube](#youtube), [Presse-papiers](#presse-papiers), [Galerie](#galerie), [Apparence](#apparence), [Statistiques](#statistiques), [Éditeur](#éditeur), [Liens](#liens), [Formats](#formats-dimage), [Raccourcis](#raccourcis), [Questions](#questions), [Compiler](#compiler)

## Ce que fait le logiciel

1. Capture d'une zone avec un raccourci qui marche partout dans Windows. Tu peux choisir Impr écran.
2. Film d'une zone en GIF animé, jusqu'à 60 secondes.
3. Vidéo de l'écran avec le son, et replay des dernières secondes, avec le moteur d'OBS Studio. OBS n'est jamais ouvert.
4. Éditeur avec flèche, texte, dessin, flou, numéros, surligneur et recadrage.
5. Galerie avec recherche, favoris, épingles, collections et corbeille.
6. Lien pour partager une image ou une vidéo, sans créer de compte.
7. Six formats : PNG, WebP, JPG, TIFF, BMP et GIF, avec un guide pour choisir.
8. Démarrage avec Windows et icône près de l'horloge.
9. Douze thèmes, une page Statistiques et un menu rapide près de l'horloge.
10. Un programme de moins de 3 Mo écrit en Rust, sans Electron ni navigateur intégré.

![La galerie de Zonshot](images/galerie.png)

## Installer

<img src="images/installateur.png" width="640" alt="L'installateur de Zonshot">

1. Lance le fichier `Installateur.exe` et clique sur "Installer".
2. Windows demande ton accord si le dossier est protégé, comme Program Files.
3. Le programme n'est pas signé. Si Windows affiche "Windows a protégé votre ordinateur", vérifie que le fichier vient de cette page, clique sur "Informations complémentaires" puis "Exécuter quand même".

Pour vérifier le fichier, compare le résultat de `Get-FileHash` avec l'empreinte `sha256` affichée à côté du fichier sur la page de la version.

**Mettre à jour** : Zonshot cherche une nouvelle version au démarrage puis une fois par jour. Il t'affiche "Nouvelle version" avec un bouton "Installer". Le même bouton est dans le menu près de l'horloge et dans la page À propos. Rien ne s'installe sans ton clic. Windows peut demander ton accord pour écrire dans le dossier du programme. Tes réglages, tes liens et ton classement sont gardés. La mise à jour automatique commence avec la version 1.7.0 : installe celle là à la main une fois.

**Désinstaller** : Paramètres de Windows, Applications, Zonshot. Tes captures ne sont jamais supprimées. Tu choisis si les réglages partent aussi.

Au premier lancement, une page de bienvenue te fait choisir un thème, tes raccourcis et ton dossier.

<img src="images/bienvenue.png" width="640" alt="La page de bienvenue">

## Capturer une image

1. Appuie sur F8.
2. Dessine la zone. La taille s'affiche et une loupe t'aide à viser au pixel près.
3. Relâche. L'image est copiée et rangée dans `Images\Zonshot`.

<img src="images/selection.png" width="720" alt="Sélection d'une zone, avec sa taille et la loupe">

Échap annule. Le raccourci, l'assombrissement de l'écran, la loupe et les lignes de repère se règlent dans Paramètres.

## Filmer un GIF

1. Appuie sur Ctrl + F8 et choisis la zone. Le film démarre tout de suite.
2. Appuie encore sur Ctrl + F8, ou sur "Terminer".
3. Colle le GIF dans Discord avec Ctrl + V.

<img src="images/gif-film.png" width="720" alt="Zonshot filme une zone, avec le temps et le poids du GIF">

La durée et le poids s'affichent pendant le film. La croix jette le film. Tu choisis 10, 15 ou 20 images par seconde et la taille maximale.

Ce GIF a été filmé avec Zonshot. Il dure 9 secondes et pèse 178 Ko :

<img src="images/exemple-gif.gif" width="560" alt="Un petit jeu filmé avec Zonshot">

## Vidéo et replay

![La page Vidéos](images/videos.png)

La première fois, clique sur "Installer le moteur" dans la page Vidéos. Zonshot prend sur la page officielle d'OBS Studio les seuls fichiers utiles, 23 Mo au lieu de 236, et vérifie chacun d'eux.

1. Ctrl + F9 commence l'enregistrement, une deuxième fois le termine.
2. Le replay garde en continu les 15 dernières secondes, jusqu'aux 5 dernières minutes. Ctrl + F10 en fait un fichier.
3. Le replay peut attendre un programme en plein écran. Le reste du temps, rien ne tourne.
4. Six qualités : Léger (720p, 30 images par seconde), Standard (720p, 60), Qualité (1080p, 60), 1440p, 4K et Personnalisé, jusqu'à 120 images par seconde.
5. Choix de l'écran, son du PC, micro, volumes, réduction de bruit et pistes séparées.
6. Fichiers MP4 dans `Vidéos\Zonshot`, ou dans le dossier de ton choix. Un enregistrement coupé net reste lisible.

**Monter une vidéo** : passe la souris sur une vidéo et clique sur le clap. Coupe avec le ciseau, supprime un morceau, glisse-le pour changer l'ordre, tire ses bords pour l'ajuster. Séparer le son montre les pistes Bureau et Micro sous la vidéo, chacune avec son volume. Exporte en format d'origine, 16:9, 1:1, 4:5 ou 9:16. L'original ne change pas.

**Partager une vidéo** : passe la souris dessus et clique sur la chaîne. Le lien copié ouvre directement le lecteur, sans page de téléchargement. Jusqu'à 200 Mo, il n'a pas de date de fin et le nombre de vidéos n'est pas limité. De 200 Mo à 1 Go, il dure 3 jours.

![Les réglages de la vidéo](images/video-reglages.png)

La page Vidéos a deux onglets. **Clips** montre tes captures et tes replays. **Vidéos** montre un dossier que tu choisis, gardé en mémoire. Un clic sur une vidéo l'ouvre dans un lecteur intégré : lecture, pause, barre d'avancement, son et plein écran. Le lecteur lit tous les formats courants (MP4, MKV, WebM, MOV, AVI, WMV, FLV, TS, GIF et d'autres) sans rien installer sur Windows. Son moteur est téléchargé une seule fois au premier lancement. La carte graphique décode l'image quand c'est possible, donc c'est fluide et ça ne charge presque pas le processeur.

La carte graphique encode la vidéo quand elle le peut (NVIDIA, AMD ou Intel), sinon le processeur s'en charge. Sur un PC sans carte graphique, prends Léger.

Le moteur tourne dans son propre programme, `Zonshot-video.exe`, et se ferme dès qu'il ne filme plus. Le replay garde ses images en RAM : Zonshot affiche le maximum en Mo avant que tu l'actives. Rien n'est injecté dans les jeux.

## YouTube

Dans le menu, YouTube est juste au-dessus de Corbeille. Colle le lien d'une vidéo ou d'un short, choisis vidéo et son, vidéo sans son ou audio MP3, puis 720p, 1080p ou la meilleure qualité. Le fichier arrive dans `Vidéos\YouTube`.

C'est gratuit et sans compte. Le travail est fait par [yt-dlp](https://github.com/yt-dlp/yt-dlp), [QuickJS](https://github.com/quickjs-ng/quickjs) et [ffmpeg](https://ffmpeg.org), trois logiciels libres que Zonshot télécharge au premier usage, environ 120 Mo. YouTube demande parfois une pause après beaucoup de téléchargements : réessaie quelques minutes plus tard. Ne télécharge que tes vidéos, ou celles que tu as le droit de garder.

## Presse-papiers

Zonshot garde ce que tu copies avec Ctrl + C, textes et images, jusqu'à 500 éléments. Win + Alt + V ouvre l'historique de n'importe où : tape un mot, appuie sur Entrée, puis colle avec Ctrl + V. Tu peux épingler, supprimer, vider, mettre en pause une heure, ou tout couper.

Win + V appartient à Windows. Dans Presse-papiers, Réglages, un bouton demande à Windows de le lâcher, et un autre le lui rend.

Tout reste dans `%LOCALAPPDATA%\Zonshot\Presse-papiers`, chiffré avec ta session Windows. Rien ne part sur Internet. Les copies d'un gestionnaire de mots de passe, ou marquées privées par leur application, ne sont jamais gardées. Zonshot ignore aussi ce qui ressemble à un mot de passe, une carte bancaire, un IBAN ou une clé : c'est une estimation, elle peut se tromper.

## Galerie

Toutes tes captures sont là, triées et faciles à retrouver.

1. Recherche par nom, date ou collection.
2. Filtres : aujourd'hui, cette semaine, ce mois-ci, favoris.
3. Collections pour ranger tes images, par exemple Jeux ou Boulot.
4. Épingles pour garder une image en haut.
5. Corbeille : une image supprimée y reste tant que tu ne la vides pas.

<img src="images/menu.png" width="720" alt="Le menu du clic droit sur une capture">

## Apparence

Douze thèmes, sombres et clairs. Tu peux aussi garder un thème et changer sa couleur, avec les huit proposées ou la tienne. Le cadre de capture, les notifications et le menu prennent les mêmes couleurs.

![Quatre thèmes : Prune, Givre, Braise et Charbon](images/themes.png)

L'arrondi des coins se règle aussi. Sur un PC peu puissant, coupe les animations.

## Statistiques

Tes captures par jour, par mois et par heure, tes formats, tes collections, ta série de jours et tes records. Tout est calculé sur ton PC.

![La page Statistiques](images/statistiques.png)

## Menu près de l'horloge

Clic droit sur l'icône pour capturer une zone, tout l'écran ou un GIF, filmer, garder un clip, revoir la dernière capture ou suspendre les raccourcis.

<img src="images/menu-horloge.png" width="640" alt="Le menu de Zonshot près de l'horloge">

## Éditeur

![L'éditeur d'images](images/editeur.png)

Dix outils, chacun avec sa touche : Sélection (V), Recadrer (C), Texte (T), Dessin (D), Flèche (F), Rectangle (R), Cercle (E), Surligneur (S), Flou (B) et Numéro (N).

Ctrl + Z annule, Ctrl + Y rétablit. À l'enregistrement, tu choisis entre une nouvelle image et le remplacement de l'original.

## Liens

Glisse une ou plusieurs images dans la fenêtre, ou une vidéo MP4. Chacune part en ligne et son lien est copié. Tu peux aussi coller une image avec Ctrl + V.

![La page Liens](images/liens.png)

Le bouton "Photos" montre toutes les images mises en ligne, avec leur lien :

<img src="images/photos.png" width="720" alt="Les photos mises en ligne">

Tu choisis l'hébergeur dans Paramètres. Aucun ne demande de compte.

| Hébergeur | Durée du lien | Taille maximale |
| --- | --- | --- |
| [Catbox](https://catbox.moe) | sans date de fin | 200 Mo |
| [Litterbox](https://litterbox.catbox.moe) | 72 heures | 1 Go |
| [Uguu](https://uguu.se) | 3 heures | 128 Mo |

Si l'hébergeur choisi ne répond pas, les deux autres prennent le relais. Ce relais se coupe dans Paramètres.

Une vidéo de plus de 200 Mo passe toute seule chez Litterbox.

**Attention** : toute personne qui a le lien voit l'image ou la vidéo. Zonshot ne peut pas la retirer du site. Ces sites sont indépendants de Zonshot et ont leurs propres conditions.

## Formats d'image

![Le guide des formats](images/guide-formats.png)

| Format | Pour quoi faire |
| --- | --- |
| PNG | presque tout, image identique au pixel près. Choisi au départ |
| WebP | gagner de la place |
| JPG | les photos et les jeux |
| TIFF | l'impression et la retouche |
| BMP | les vieux logiciels, sans compression |
| GIF | les animations, 256 couleurs |

Le bouton "Convertir" crée une copie dans un autre format. L'original ne change pas.

<img src="images/convertir.png" width="720" alt="Convertir une image ouverte">

## Raccourcis

| Touche | Effet |
| --- | --- |
| F8 | capturer une zone |
| Ctrl + F8 | filmer une zone en GIF, puis terminer |
| Ctrl + F9 | enregistrer l'écran en vidéo, puis terminer |
| Ctrl + F10 | garder les dernières secondes du replay |
| Win + Alt + V | ouvrir l'historique du presse-papiers |
| Échap | annuler, fermer |
| Ctrl + F | chercher dans la galerie |
| Flèches, Entrée | se déplacer, ouvrir |
| Ctrl + C | copier l'image |
| Ctrl + E | modifier l'image |
| Ctrl + D | ajouter aux favoris |
| Ctrl + L | créer ou copier le lien |
| Ctrl + V | mettre en ligne l'image copiée, dans la page Liens |
| Suppr | mettre à la corbeille |
| F5 | actualiser |

Les raccourcis F8, Ctrl + F8, Ctrl + F9 et Ctrl + F10 se changent dans Paramètres.

![Les paramètres](images/parametres.png)

## Mémoire

Zonshot est coupé en deux. Un petit gardien reste actif pour le raccourci et la capture. La fenêtre, le menu près de l'horloge, l'enregistrement d'un GIF et le moteur vidéo se lancent à la demande et se ferment ensuite.

Pendant un jeu en plein écran, Zonshot n'affiche rien et n'ouvre rien. Tes captures sont enregistrées en silence, et le jeu garde la priorité.

La page À propos montre la RAM utilisée sur ton PC, en veille et fenêtre ouverte.

## Vie privée

1. Tes captures restent sur ton PC.
2. Une image ou une vidéo part sur Internet seulement si tu crées un lien ou si tu la déposes dans la page Liens.
3. Zonshot n'envoie aucune statistique.
4. Pour les mises à jour, Zonshot contacte GitHub. Il télécharge la fiche de la dernière version et vérifie sa signature. Le moteur vidéo vient aussi de GitHub, quand tu cliques sur "Installer le moteur".
5. Les JPG mis en ligne partent sans le lieu ni le modèle de l'appareil photo.

## Questions

**Comment utiliser la touche Impr écran ?**
Ouvre Paramètres, clique sur le raccourci et appuie sur Impr écran. Si Windows ouvre son propre outil, coupe cette option dans les paramètres de Windows : Accessibilité, Clavier sur Windows 11, ou Options d'ergonomie, Clavier sur Windows 10.

**Où sont mes fichiers ?**
Les captures sont dans `Images\Zonshot`, les vidéos dans `Vidéos\Zonshot`. Le moteur vidéo est dans `%LOCALAPPDATA%\Zonshot`. Les réglages, les liens et le classement sont dans `%APPDATA%\Zonshot`.

**Comment couper les notifications ?**
Paramètres, Notifications : Toutes, Erreurs ou Aucune.

**Le cadre se voit dans mon GIF.**
Il faut Windows 10 version 2004 ou plus récent pour le cacher.

**La croix ne ferme pas Zonshot.**
Il reste près de l'horloge pour garder le raccourci. Quitte depuis l'icône, ou coupe "Fermer vers la zone de notification" dans Paramètres.

**J'ai trouvé un bug.**
[Ouvre un ticket](https://github.com/Lucas12346548/Zonshot/issues) avec ta version de Windows, celle de Zonshot et une capture.

## Compiler

Sous Windows, installe [Rust](https://rustup.rs) et Visual Studio Build Tools avec "Développement Desktop en C++", puis :

```powershell
cargo build --release
cargo build --release -p zonshot-installateur
```

Sous Linux (Ubuntu), vers Windows :

```sh
sudo apt install mingw-w64
rustup target add x86_64-pc-windows-gnu
cargo build --release --target x86_64-pc-windows-gnu
cargo build --release --target x86_64-pc-windows-gnu -p zonshot-installateur
```

L'ordre compte : l'installateur contient le programme. Les versions publiées sont compilées sous Linux. Les tests se lancent sous Windows avec `cargo test --workspace`.

## Publier une version

1. Change le numéro dans `Cargo.toml` et dans `installateur/Cargo.toml`.
2. Lance `cargo check` pour mettre à jour `Cargo.lock`.
3. Note les changements dans `CHANGEMENTS.md`, sous `## Version X`.
4. Envoie les changements sur la branche `main`.

GitHub compile le logiciel et l'installateur, essaie la mise à jour sur Windows, puis publie la version dans Releases avec les notes et la fiche signée `zonshot-update.txt`. Une version déjà publiée n'est pas remplacée.

La signature utilise le secret `UPDATE_SIGNING_KEY` du dépôt. Il doit correspondre à la clé publique écrite dans `src/update.rs`. Sans lui, rien n'est publié.

## Dossiers du dépôt

| Dossier | Contenu |
| --- | --- |
| `src` | le logiciel, en Rust |
| `installateur` | l'installateur, en Rust |
| `assets` | le logo, l'icône et le manifeste |
| `images` | la bannière, le logo et les captures de cette page |
| `licences` | les licences des composants tiers |

Les captures de cette page viennent d'un PC de test, avec des images et des liens d'exemple. La police change un peu sur Windows.

## Licence

[MIT](LICENSE) pour le code de ce dépôt. Les composants tiers gardent la leur, voir [licences](licences). Le moteur vidéo est celui d'[OBS Studio](https://github.com/obsproject/obs-studio), un logiciel libre sous licence GPL version 2 ou ultérieure. Zonshot ne le contient pas : il le télécharge à ta demande. Zonshot n'est pas lié au projet OBS.
