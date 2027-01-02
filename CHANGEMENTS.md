# Changements

## Version 1.32.14

1. Un clic sur un mot détecté à l’écran ouvre les actions Copier, YouTube, Google et Lire. Les liens peuvent aussi être sélectionnés avant ouverture.
2. Le menu de sélection utilise des coins arrondis, des couleurs et une typographie cohérentes avec ZonShot.

## Version 1.32.13

1. Les miniatures vidéo restent en cache local après un redémarrage. Le cache est limité à 64 Mo et se renouvelle lorsque les fichiers changent.
2. Deux miniatures visibles peuvent se charger simultanément, sans répéter les demandes déjà en cours.

## Version 1.32.12

1. Les pistes du montage sont remontées pour laisser une marge sous la piste micro.

## Version 1.32.11

1. Le texte d’aide superposé à la timeline du montage est retiré.

## Version 1.32.10

1. Le bouton trombone est retiré de la barre supérieure. Les transferts apparaissent en bas à droite pendant leur activité.

## Version 1.32.9

1. Le bouton « Montage multipiste » est retiré. Le clap sur chaque vidéo ouvre le monteur simple.
2. Le monteur conserve la découpe et la séparation du son. L’enregistrement utilise le format original.
3. Les transferts distinguent « Fichier trop gros », l’espace insuffisant et une connexion interrompue.

## Version 1.32.8

1. La sélection d’un clip positionne l’aperçu au temps choisi. Les aperçus sont actualisés après modification et à la réouverture d’un projet.
2. Les déplacements entre pistes sont enregistrés même sans déplacement horizontal. Les commandes indisponibles sont grisées.
3. La bibliothèque et la timeline occupent moins d’espace inutile. Le plein écran dispose de commandes dédiées et masque les notifications de transfert.
4. Les essais vidéo vérifient les couleurs réellement rendues aux différents instants d’un montage multipiste.

## Version 1.32.7

1. Les commandes de lecture sont regroupées sous l’aperçu. Les actions du montage et de l’historique sont mieux espacées et identifiées.
2. La bibliothèque charge plusieurs miniatures vidéo en parallèle avec une limite de trois tâches. Elle utilise aussi ffmpeg lorsqu’il est disponible.
3. Les essais Windows du montage vérifient les nouvelles positions des commandes et le chargement des miniatures.

## Version 1.32.6

1. Les pages Vidéos, Liens, Statistiques, Paramètres, Apparence, Guide et YouTube utilisent la largeur disponible.
2. La fenêtre accepte des tailles plus petites. La navigation latérale se resserre et les collections s’effacent si la hauteur manque.
3. Les essais Windows vérifient la navigation à plusieurs tailles de fenêtre.

## Version 1.32.5

1. La bibliothèque et la prévisualisation occupent deux panneaux équilibrés. La timeline dispose de davantage d’espace.
2. Le zoom est identifié et placé à droite de la barre de montage.
3. Les essais Windows vérifient également le chargement d’une miniature vidéo.

## Version 1.32.4

1. Les miniatures vidéo utilisent aussi ffmpeg lorsqu'il est déjà installé et que Windows ne fournit pas de miniature.
2. Les pistes du montage sont plus hautes et mieux séparées. La bibliothèque affiche un emplacement identifiable pendant le chargement.
3. Les paramètres du projet et du clip sélectionné sont regroupés dans la fenêtre d’export. La prévisualisation dispose de toute la largeur restante.

## Version 1.32.3

1. Le monteur importe plusieurs vidéos, images et sons depuis la bibliothèque. Les médias importés restent disponibles après redémarrage.
2. La bibliothèque, la prévisualisation et les propriétés occupent des panneaux séparés au-dessus de la timeline. Les propriétés défilent si nécessaire.
3. La timeline distingue les pistes et affiche les miniatures disponibles. Les réglages du projet, le codec et les pistes sont conservés.
4. Les commandes du montage sont vérifiées dans une fenêtre Windows avant publication, avec import, lecture, découpe, déplacement et export MP4.

## Version 1.32.2

1. Les gros fichiers sont envoyés par fragments vers Google Drive, OneDrive et Dropbox.
2. Le panneau des transferts indique les fichiers trop volumineux et l’espace cloud insuffisant.

## Version 1.32.1

1. « Monter la vidéo » ouvre directement le montage multipiste avec le fichier sur la première piste. Le monteur classique reste accessible dans le menu contextuel.
2. Les textes de la bibliothèque et les commandes de montage sont mieux espacés. La timeline respecte la colonne des propriétés.

## Version 1.32.0

1. Dans Vidéos, ouvre Montage multipiste pour assembler les médias de la bibliothèque, ajouter du texte et du son, régler les fondus et exporter en MP4. Les projets sont enregistrés localement.
2. Le presse-papiers capture les données avant leur remplacement et évite de filtrer les textes ordinaires contenant des mots comme « token ».
3. Background Remover propose Annuler et utilise moins de mémoire pour fusionner les tuiles. Le moteur limite ses fils de calcul.
4. Les cartes de l’onglet Vidéos affichent la durée des conteneurs pris en charge par Windows ou ffmpeg.

## Version 1.31.0
1. Le téléchargement local conserve le nom et l’extension du fichier sur mobile. Le menu de la galerie affiche « Partager en local ».
2. Le détourage affiche l’image pendant le traitement et reconnaît le moteur déjà installé. Comparez le résultat avec un curseur, choisissez le fond, copiez l’image ou exportez-la en PNG transparent ou en JPG.
3. « Informations complètes » ouvre les données techniques et les métadonnées locales des images et vidéos. La recherche et les exports TXT et JSON sont disponibles.
4. Le lecteur réduit ses réveils en pause. Le monteur arrête le calcul des formes d’onde à la fermeture des pistes. Le package MSIX de test est signé.

5. Les transferts Google Drive, OneDrive et Dropbox lisent les fichiers par blocs. Le partage mobile permet de reprendre les téléchargements par plages.

## Version 1.30.0
1. Background Remover laisse les boutons visibles sous les deux aperçus. Les miniatures du presse-papiers restent dans leur cadre.
2. Le presse-papiers traite les copies rapides séparément de la compression et reconnaît aussi les fichiers image copiés depuis l'Explorateur.
3. Le partage local affiche une page mobile avec le logo, le nom du fichier, un aperçu et un bouton de téléchargement. Les navigateurs peuvent demander une partie du fichier ou reprendre un envoi.
4. Nouvelle compilation MSIX pour les essais Windows, avec un ZIP portable et un installateur séparés dans GitHub Actions.

## Version 1.29.0
1. Background Remover détoure tes images sur ton PC avec BiRefNet-V2. Glisse une image, compare les deux aperçus et exporte un PNG. Le premier usage télécharge le modèle de 1,25 Go.
2. Le menu YouTube accueille TikTok. Choisis le dossier de destination pour tes vidéos et ton audio. La progression indique les octets reçus, la vitesse et le temps restant quand ils sont connus.
3. Suis tes envois Google Drive, OneDrive et Dropbox dans le panneau en bas à droite.
4. Le nouvel assistant de bienvenue réunit le microphone, la qualité vidéo, les raccourcis et le démarrage avec Windows. Tu peux le relancer depuis les paramètres.
5. Au clic droit sur une image ou une vidéo, choisis Partager en local. Scanne le QR code sur le même réseau pour récupérer le fichier. Le lien expire après cinq minutes.

## Version 1.28.0
1. Ouvre Presse-papiers dans le menu ou avec Ctrl + Alt + V. Active la surveillance pour retrouver tes textes et tes images, même quand Zonshot est réduit.
2. Recherche une copie, épingle-la ou recopie-la en un clic. Tu peux aussi supprimer un élément ou vider tout l'historique.
3. Jusqu'à 500 éléments chiffrés sur ton PC. Choisis une durée de conservation de 1, 7 ou 30 jours, ou garde-les sans limite de durée.
4. Mets la surveillance en pause quand tu veux. Le filtre de confidentialité ignore les secrets détectables. Certaines applications ne signalent pas les données sensibles.

## Version 1.27.0
1. Nouveau menu YouTube, juste au-dessus de Corbeille. Colle le lien d'une vidéo ou d'un short, choisis vidéo et son, vidéo sans son ou audio MP3, en 720p, 1080p ou dans la meilleure qualité.
2. Le fichier va dans Vidéos, YouTube. De là, tu peux le lire ou l'ouvrir dans le monteur.
3. Gratuit : le travail est fait par yt-dlp, un logiciel libre. Zonshot le télécharge au premier usage, vérifie son empreinte et le tient à jour tout seul.
4. Tu choisis l'écran de la notification des clips et des vidéos : Vidéos, Réglages, Notification. Par défaut, elle suit ton jeu.

## Version 1.26.0
1. La carte en haut à gauche s'affiche toujours, sur le bureau comme devant un jeu, même si tu as coupé les autres notifications. Elle a son propre bouton : Réglages vidéo, Confirmation.
2. Nouveaux sons de confirmation : Doux, Cristal, Bulle ou Grave. Clique pour les écouter.
3. Monteur : Séparer le son montre les pistes sous la vidéo, Bureau et Micro, avec la forme du son. Règle le volume de chaque piste, coupe le son d'une piste, ou seulement d'un morceau avec la poubelle.
4. Enregistrement en 1440p et en 4K.
5. Visualiseur de frappe redessiné : touches en relief, lettres nettes, les deux boutons du pouce de la souris. Le nom de la langue a disparu.
6. Sécurité : le lecteur vidéo et ffmpeg sont refusés si leur empreinte n'est pas la bonne. Zonshot ne charge plus aucune bibliothèque posée à côté de lui.
7. Sécurité : un site web ne peut plus annuler ou faire planter une connexion à Google Drive, OneDrive ou Dropbox.
8. Connexion aux clouds : elle ne reste plus bloquée quand le navigateur ouvre une connexion d'avance.
9. Monteur : appuyer sur Suppr en tenant un morceau à la souris ne ferme plus Zonshot.

## Version 1.25.0
1. Nouveau : une carte animée en haut à gauche quand un enregistrement démarre, quand un clip est gardé et quand une vidéo est enregistrée. Elle ne se voit jamais dans la vidéo.
2. Nouveau : un son de confirmation pour les clips et les vidéos, aussi en jeu plein écran. Il se coupe dans les réglages de la vidéo, Raccourcis et dossier.
3. Visualiseur de frappe : il ne s'affiche plus sur ton écran, seulement dans les clips et les vidéos. Changer un réglage relance le replay avec le nouveau choix. Il n'est plus dans les GIF.
4. Monteur : la frise est refaite. Supprimer un morceau l'enlève vraiment et referme le trou. Glisse un morceau pour changer l'ordre. Tire ses bords pour le raccourcir ou le rallonger.
5. Monteur : l'aperçu joue exactement le montage, et montre l'image du bord que tu tires. La flèche retour et Échap ferment vraiment, les boutons ne passent plus sous ceux de la fenêtre.
6. Monteur : l'export marche sans carte NVIDIA, coupe à l'image près et montre son avancement. L'aperçu est recadré comme l'export.
7. Monteur : séparer le son crée un fichier par piste. Le lecteur se télécharge tout seul au premier usage.
8. Lecture de texte : la sélection va au mot près et suit l'ordre des lignes. Ctrl + C copie, Ctrl + A prend tout. Lâcher la souris loin à droite ne saute plus au texte du bas.
9. Éditeur : l'outil Texte marche à chaque clic. Avant, le champ disparaissait une fois sur deux.
10. Recherche : taper le nom exact d'une image ne montre plus celles dont la date contient les mêmes chiffres.
11. À propos : les notes des dernières versions se lisent à toutes les tailles de fenêtre. Un point apparaît quand une nouvelle version a des notes.
12. Page Vidéos vide : le bouton Dossier ne chevauche plus le bandeau d'enregistrement.

## Version 1.24.0
1. Monteur : l'aperçu prend maintenant la forme du format choisi (16:9, 1:1, 4:5, 9:16) et affiche ses dimensions. On voit tout de suite l'effet du bouton de format.

## Version 1.23.0
1. Visualiseur de frappe réparé. Il n'apparaissait que pendant les GIF. Maintenant il s'affiche aussi pendant l'enregistrement vidéo et le replay, dans le coin choisi, et il est bien filmé.

## Version 1.22.0
1. Menu Zonshot du clic droit réparé : le sous-menu s'ouvrait vide, il affiche maintenant les formats. Il apparait aussi dans les explorateurs comme RustyFiles.
2. Lecteur de texte : on sélectionne comme du texte, du début à la fin en suivant les lignes. Plus de cadre autour de chaque bout, surlignage bleu de la sélection.
3. Les réglages du visualiseur de frappe sont dans le menu des réglages vidéo, plus dans Paramètres.
4. Les notes de chaque version sont visibles dans l'appli, page À propos.
5. Animations plus vives et plus nettes.

## Version 1.21.0
1. Mini monteur vidéo. Dans la galerie Vidéos, l'icône clap sur une vidéo ouvre le monteur. Tu coupes à la tête de lecture avec le ciseau, tu choisis un morceau et tu le supprimes, flèches annuler et rétablir. Aperçu par le lecteur intégré, timeline à segments.
2. Recadrage en plusieurs formats : original, 16:9, 1:1, 4:5, 9:16. Bouton pour séparer le son. Encodage GPU si présent, optimisé pour les petits PC.
3. Le montage se range au même endroit que la vidéo d'origine, clip ou vidéo, avec un badge Montage rouge dans la galerie.
4. Clic droit sur une vidéo : lire, monter, copier, transférer vers Google Drive, OneDrive et Dropbox, créer un lien, supprimer.

## Version 1.20.1
1. Moteur de montage optimisé pour les petits PC. La coupe sans recadrage reste en copie de flux, zéro charge processeur et instantanée. Le recadrage sort en yuv420p, lu partout même sur vieux lecteurs, et prend le GPU si présent.
2. Les fichiers exportés démarrent tout de suite à la lecture (index placé au début).

## Version 1.20.0
1. Base du mini monteur vidéo. Le moteur sait couper un passage, recadrer en plusieurs formats (short 9:16, carré, portrait, paysage) et séparer la piste son dans un fichier à part.
2. La coupe sans recadrage se fait en copie de flux, donc instantanée et sans perte. Le recadrage prend l'encodage matériel du GPU si présent (NVIDIA NVENC, AMD AMF, Intel QSV), sinon le processeur, pour garder le débit d'images élevé.
3. Tout passe par ffmpeg. Moteur prouvé de bout en bout sur un vrai Windows à chaque version. L'interface du monteur (aperçu, poignées de coupe, boutons) arrive ensuite.

## Version 1.19.0
1. Nouveau: visualiseur de frappe pendant l'enregistrement, dans le style Medal. Un petit clavier compact et une souris s'affichent dans un coin du clip, et les touches s'allument quand tu les presses. Les clics et la molette de la souris aussi.
2. Dix dispositions de clavier au choix, les plus connues d'abord (QWERTY, AZERTY, QWERTZ, Dvorak, Colemak...), et la langue de ton clavier Windows affichée en haut.
3. Les touches s'allument par leur position physique, donc l'allumage est juste quelle que soit la disposition choisie.
4. Un message rouge Clavier déconnecté ou Souris déconnectée apparait si le périphérique est débranché, et disparait tout seul au rebranchement.
5. Choix du coin, et possibilité de montrer ou non la souris. À activer dans Réglages, section Visualiseur de frappe.
6. Optimisé: objets graphiques créés une seule fois, double tampon sans scintillement, et redessin uniquement quand une touche change.

## Version 1.18.3
1. Fenêtre adaptée aux petites résolutions. La taille minimale ne dépasse plus jamais l'écran courant, donc la fenêtre reste réductible et entièrement visible même sur un petit écran ou en DPI élevé. L'adaptation au DPI et le recalcul des colonnes selon la largeur étaient déjà en place.

## Version 1.18.2
1. Vérification en plus: à chaque version, sur un vrai Windows, on demande au shell de construire le menu clic droit d'un fichier et on confirme que l'entrée Zonshot y figure. Le menu est donc prouvé présent, pas seulement les clés du registre.

## Version 1.18.1
1. La conversion par clic droit est maintenant vérifiée de bout en bout sur un vrai Windows à chaque version: téléchargement réel de ffmpeg, extraction, conversion d'une image en jpg et d'une vidéo avec son en mp3, et pose puis retrait du menu dans le registre.

## Version 1.18.0
1. Nouveau: conversion de fichiers par le clic droit de Windows. Clic droit sur un fichier, menu Zonshot, tu choisis l'extension, le fichier est converti sans rien ouvrir. Le menu est intelligent: sur une image il propose png jpg webp bmp gif, sur une vidéo mp4 mkv webm gif plus mp3 et wav pour sortir le son, sur un audio mp3 wav ogg flac m4a.
2. La conversion est faite par ffmpeg, téléchargé une seule fois à la première utilisation (environ 45 Mo), comme le moteur vidéo. Rien n'est embarqué dans Zonshot.
3. Sur Windows 10 le menu est dans le clic droit normal, sur Windows 11 sous Afficher plus d'options. À activer dans Réglages, section Windows.
4. Le fichier d'origine n'est jamais écrasé, un numéro est ajouté si besoin.

## Version 1.17.3
1. Rendu logiciel de secours. Si l'accélération matérielle n'est pas dispo ou plante (PC sans carte graphique, machine virtuelle, bureau à distance, pilote cassé), le logiciel bascule tout seul en rendu logiciel au lieu de ne pas démarrer. Zonshot marche maintenant sur n'importe quelle machine Windows.

## Version 1.17.2
1. Lecture des GIF optimisée. Le tampon de lecture est réutilisé d'une image à l'autre au lieu d'être réalloué à chaque image et à chaque boucle. Moins de CPU, moins de pression sur la mémoire, plus stable. La RAM reste au minimum, un GIF n'est jamais chargé en entier.

## Version 1.17.1
1. Lecture de texte plus rapide: les cadres et soulignés sont dessinés une seule fois dans le fond, le glissement de sélection ne recalcule plus rien.
2. Une copie inutile de tout l'écran en mémoire a été supprimée.
3. Si rien n'est détecté, un message s'affiche au lieu de ne rien faire, et il explique quoi faire si l'OCR est indisponible (pack de langue Windows).
4. Plus de tests automatiques sur la détection des liens, des mails et la sélection.

## Version 1.17.0
1. Nouveau: lecture de texte à l'écran. Une touche (F9 par défaut, réglable dans Capture) fige l'écran et lit tout le texte avec le moteur OCR de Windows. Tu glisses sur le texte, une barre propose Copier, Google, YouTube, Ouvrir (si c'est un lien ou un mail) et Lire à voix haute.
2. Les liens repérés à l'écran sont soulignés en bleu, un clic les ouvre. Les QR codes sont encadrés, un clic ouvre leur lien.
3. Tout en local: capture, OCR et QR ne passent par aucun serveur. La voix utilise celle de Windows, hors ligne.
4. À venir: traducteur intégré multilingue sur le texte sélectionné.

## Version 1.16.2
1. Nettoyage interne: les outils communs aux trois services cloud (Google Drive, OneDrive, Dropbox) étaient copiés trois fois. Ils sont maintenant écrits une seule fois, environ 400 lignes de code en moins. Rien ne change pour toi.
2. Plus de tests automatiques pour fiabiliser les connexions cloud.

## Version 1.16.1
1. Barre de lecture: corrigé un cas où elle pouvait rester figée quand tu déplaces tout à la fin d'une vidéo.
2. Envoi d'un clip vers le cloud: le message ne dit plus "image gardée dans le presse-papiers" pour une vidéo. Le lien est copié à la place.
3. Protection mémoire: un fichier trop lourd est refusé proprement avant l'envoi (OneDrive 250 Mo, Google Drive 500 Mo, Dropbox 150 Mo) au lieu de saturer la RAM.

## Version 1.16.0
1. Version de stabilité. Le système multilingue est retiré pour l'instant, le temps de le fiabiliser. Rien ne change pour toi, toutes les fonctions de la 1.15.1 restent là (Dropbox, clips, lecteur vidéo).

## Version 1.15.1
1. Connexion Dropbox corrigée. L'adresse de redirection colle maintenant exactement à celle déclarée dans la console Dropbox (avec le slash final).

## Version 1.15.0
1. Dropbox. Dans Paramètres, section Stockage Cloud, tu connectes ton compte Dropbox en un clic (OAuth sécurisé avec PKCE, sans aucun secret dans l'appli). Zonshot envoie dans un dossier Zonshot sur ton Dropbox, avec un lien de partage copié. Envoi automatique et clic droit Transférer vers Dropbox, comme Google Drive et OneDrive.
2. Clips sans jeu en plein écran. Le replay peut tourner tout le temps, pas seulement pendant un jeu. Le réglage se trouve dans Vidéo, Replay, « Seulement en plein écran » (mets-le sur arrêt pour clipper à tout moment, même sur le bureau). Les nouvelles installations l'ont déjà sur arrêt.
3. Clip pendant un enregistrement. Garder un clip pendant que tu enregistres ne coupe plus l'enregistrement : le replay tourne aussi durant l'enregistrement.

## Version 1.14.2
1. Image du lecteur plus nette. Mise à l'échelle haute qualité (spline36) au lieu du filtrage basique, pour une image proche de VLC. Le calcul reste sur la carte graphique, donc processeur et mémoire restent bas, et le cache a été réduit pour moins de RAM.
2. Vrai plein écran. Le bouton plein écran du lecteur enlève la bordure et couvre tout l'écran, au lieu de juste agrandir la fenêtre. Échap revient à la fenêtre.
3. Barre de progression sans saut. Quand tu déplaces la lecture, la barre reste à l'endroit choisi au lieu de revenir une fraction de seconde en arrière.

## Version 1.14.1
1. Les vidéos partent aussi sur le cloud. Avec l'envoi automatique activé, chaque enregistrement et chaque clip part tout seul vers Google Drive et OneDrive, comme les captures. Le clic droit Transférer marche déjà pour les vidéos.

## Version 1.14.0
1. OneDrive. Dans Paramètres, section Stockage Cloud, tu connectes ton compte Microsoft en un clic (OAuth sécurisé avec PKCE, sans client secret). Zonshot envoie dans un dossier Zonshot sur ton OneDrive.
2. Envoi automatique vers OneDrive : chaque nouvelle capture peut partir toute seule, comme pour Google Drive.
3. Envoi manuel : clic droit sur une capture, Transférer vers OneDrive. Le lien est copié.
4. Choix du presse-papiers après un envoi auto : nouvelle option Copier le lien plutôt que l'image. Activée, le lien cloud est copié ; désactivée, l'image reste dans le presse-papiers. Vaut pour Google Drive et OneDrive.
5. Les jetons OneDrive sont chiffrés sur ta machine (DPAPI) et renouvelés tout seuls. Déconnexion possible à tout moment.

## Version 1.13.2
1. Animations plus légères. Retour à une animation simple et nette qui se pose vite, pour moins charger le processeur.

## Version 1.13.1
1. Google Drive est maintenant actif : la connexion fonctionne.

## Version 1.13.0
1. Google Drive. Dans Paramètres, section Stockage Cloud, tu connectes ton compte Google en un clic (OAuth sécurisé avec PKCE). Zonshot crée un dossier Zonshot sur ton Drive.
2. Envoi automatique : chaque nouvelle capture peut partir toute seule vers Google Drive.
3. Envoi manuel : clic droit sur une capture, Transférer vers Google Drive. Le lien est copié.
4. Les jetons de connexion sont chiffrés sur ta machine (DPAPI) et renouvelés tout seuls. Déconnexion possible à tout moment.

## Version 1.12.5
1. Vidéos bien plus légères. Le débit baisse d'environ un tiers (un 1080p 60 ips passe d'environ 150 Mo à 100 Mo) et les encodeurs de la carte graphique utilisent un préréglage plus efficace, pour garder une image proche à ce poids réduit.

## Version 1.12.4
1. Moins de processeur avec beaucoup de vidéos. Une miniature qui échoue n'est plus redemandée en boucle, et le cache est assez grand pour garder une page entière.

## Version 1.12.3
1. Animations repensées. Un mouvement de ressort qui accélère puis freine en douceur, fluide et sans à-coups, pour une impression plus moderne partout dans l'appli.

## Version 1.12.2
1. Miniatures des vidéos réparées. Elles s'affichent maintenant pour tous les formats (MKV, AVI, MOV et les autres), comme dans l'explorateur Windows, et pas seulement pour les MP4.

## Version 1.12.1
1. Pistes séparées corrigées. Avec le son du PC et le micro sur leurs propres pistes, l'enregistrement écrit bien les trois pistes (mixage, PC, micro). Les logiciels de montage les voient séparées.

## Version 1.12.0
1. Huit nouveaux thèmes : Océan, Minuit, Néon, Rubis, Or, Menthe, Ciel, Sable.
2. Le lecteur accepte beaucoup plus de formats dans l'onglet Vidéos : MKV, AVI, MOV, WMV, FLV, TS, 3GP, OGV, MXF, DivX et d'autres.
3. Un deuxième appui sur Liens referme la page et revient à la galerie.

## Version 1.11.1
1. Nouvelle barre du lecteur vidéo, flottante et translucide, posée sur la vidéo.
2. Icônes nettes pour le son (avec sourdine d'un clic), le plein écran et fermer.
3. Barre d'avancement pleine largeur et temps écoulé sur total.

## Version 1.11.0
1. Nouveau moteur pour le lecteur vidéo. Il lit tous les formats courants (MP4, MKV, WebM, MOV, AVI, WMV, FLV, TS, GIF et d'autres) sans rien installer sur Windows.
2. Fini l'écran noir sur les vidéos que Windows ne savait pas lire. En cas de fichier illisible, un message clair s'affiche au lieu du noir.
3. Le moteur est téléchargé une seule fois au premier lancement du lecteur, puis gardé. Le reste de Zonshot n'alourdit pas.
4. Décodage par la carte graphique quand c'est possible, avec repli sur le processeur sinon.

## Version 1.10.4
1. Clic droit sur une image, puis Définir en fond d'écran.
2. Avec plusieurs écrans, tu choisis l'écran, ou tous les écrans d'un coup.

## Version 1.10.3
1. Page Vidéos à deux onglets. Clips : tes captures et tes replays. Vidéos : un dossier que tu choisis, gardé en mémoire.
2. Lecteur vidéo intégré. Un clic sur une vidéo l'ouvre dans Zonshot avec lecture, pause, barre d'avancement, son et plein écran.
3. La vidéo est décodée par la carte graphique, donc fluide et presque rien en processeur.

## Version 1.10.2
1. Compilé avec les outils de Microsoft et non plus mingw. Moins d'antivirus se trompent sur un programme neuf.
2. Le programme est rangé dans les ressources de l'installateur, comme le font les installateurs habituels.

## Version 1.10.1
1. Processeur : la fenêtre redessine seulement ce qui change. Mesuré sur un Windows sans carte graphique, la souris sur la galerie passe de 54 % à 19 % d'un cœur, les menus de 55 % à 40 % ou moins.
2. RAM pendant un GIF : 24 Mo avant, 18 Mo maintenant, sur le même essai. Le GIF est lu par petites bandes, sans copie complète en mémoire.
3. Une souris de jeu à 1000 Hz ne fait plus travailler la fenêtre à chaque position.

## Version 1.10.0
1. Lien pour une vidéo ou un clip : un clic, et le lien est copié. Il ouvre directement le lecteur, sans page de téléchargement.
2. Jusqu'à 200 Mo, la vidéo reste en ligne sans date de fin, chez Catbox. Le nombre de vidéos n'est pas limité.
3. De 200 Mo à 1 Go, elle passe chez Litterbox et reste 3 jours.
4. La lecture démarre sans attendre la fin du téléchargement.
5. La page Liens accepte aussi les vidéos MP4.
6. Corrigé : les boutons d'une vidéo clignotaient quand la souris passait dessus.

## Version 1.9.0
1. Vidéo : enregistre ton écran avec le moteur d'OBS Studio. OBS n'est jamais ouvert, tout se règle dans Zonshot.
2. Replay : Ctrl + F10 garde les dernières secondes, de 15 secondes à 5 minutes.
3. Réglages : 3 qualités prêtes et une personnalisée, choix de l'écran, souris, son du PC, micro, volumes, réduction de bruit, pistes séparées.
4. Le replay peut attendre un jeu en plein écran. Le reste du temps, le moteur est fermé et ne prend aucune RAM.
5. Page Vidéos : lire, copier, ranger ou supprimer tes vidéos et tes clips.
6. Menu près de l'horloge : filmer, arrêter et garder un clip.
7. Le moteur se télécharge en un clic, 23 Mo, et se supprime en un clic.

## Version 1.8.2
1. Lecture d'un GIF : une boucle de dessin occupait un cœur entier du processeur. Corrigé, il en faut environ 20 fois moins.
2. Menus : les animations s'arrêtent à 76 images par seconde au lieu de suivre un écran à 144 ou 240 Hz. Le processeur travaille au moins deux fois moins.
3. Les textes déjà affichés ne sont plus recalculés à chaque image.
4. Une photo ouverte en grand ne fait plus dessiner la galerie cachée derrière.
5. La version est écrite dans le nom du fichier à télécharger.

## Version 1.8.1
1. Dans le menu près de l'horloge, un clic sur la dernière capture ouvre directement la photo en grand.

## Version 1.8.0
1. Nouvelle interface : menu flottant, coins plus ronds, lueurs de couleur et animations.
2. Apparence : 12 thèmes sombres et clairs, 8 couleurs, ta propre couleur et 3 arrondis. Le cadre de capture et les notifications suivent.
3. Statistiques : captures par jour, par mois et par heure, activité, formats, collections, série de jours et records.
4. Page de bienvenue au premier lancement : thème, raccourcis et réglages de départ.
5. Nouveau menu près de l'horloge : zone, écran entier, GIF, dernière capture, suspendre les raccourcis.
6. En jeu plein écran, Zonshot n'affiche rien et n'ouvre rien. L'enregistrement laisse la priorité au jeu.
7. Animations réductibles pour les PC peu puissants.

## Version 1.7.0
1. Mise à jour automatique : Zonshot annonce la nouvelle version et l'installe quand tu le demandes.
2. Le menu près de l'horloge et la page À propos ont un bouton de mise à jour.
3. Chaque version est signée, Zonshot vérifie la signature avant d'installer.

## Version 1.6.1
1. Mémoire : une fenêtre ouverte que tu n'utilises plus rend sa mémoire à Windows au bout de quelques secondes.
2. Mémoire : seules les miniatures affichées à l'écran sont gardées quand la fenêtre est au repos.
3. La page À propos montre la RAM comme le Gestionnaire des tâches.

## Version 1.6.0
1. Capture GIF : choisis une zone, elle est filmée et devient un GIF animé. Raccourci Ctrl + F8.
2. Bouton Convertir sur une image ouverte, pour changer son format.
3. L'hébergeur des liens se choisit dans les paramètres : Catbox, Litterbox ou Uguu.
4. Mémoire : les captures très hautes, les images 4K et 8K et les envois prennent beaucoup moins de place.

## Version 1.5.0
1. Page Liens : glisse une image dans la fenêtre et son lien est copié.
2. Bouton Photos : toutes les images mises en ligne, avec leur lien.
3. Coller une image avec Ctrl + V dans la page Liens.

## Version 1.4.0
1. Six formats d'image : PNG, WebP, JPG, TIFF, BMP et GIF.
2. Guide des formats, avec les avantages et les défauts de chacun.
3. Notifications au choix : toutes, erreurs ou aucune.

## Versions 1.0 à 1.3
1. Capture d'une zone avec un raccourci, copie et enregistrement automatiques.
2. Galerie avec recherche, tri, favoris, épingles, collections et corbeille.
3. Éditeur d'images : flèche, texte, flou, numéros, recadrage et surligneur.
4. Liens sans compte, icône près de l'horloge et installateur.
