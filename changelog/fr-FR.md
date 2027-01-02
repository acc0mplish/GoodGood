# Journal des modifications

[한국어](ko-KR.md) · [English](en-US.md) · [Español](es-ES.md) · [Deutsch](de-DE.md) · [日本語](ja-JP.md) · **Français** · [Русский](ru-RU.md)

Modifications visibles par les utilisateurs dans chaque version de GoodGood. Les numéros de version suivent le format 2027.1.2-1 : la date et l’ordre de la version ce jour-là. Ce fichier est traduit du [journal des modifications en coréen](ko-KR.md), auquel il correspond entrée par entrée.

## [2027.1.3-1](https://github.com/acc0mplish/GoodGood/compare/v2027.1.2-6...v2027.1.3-1) - 2027-01-03

### Nouvelles fonctionnalités

- Configurer la plage de capture du trafic et les hôtes de contournement du déchiffrement TLS ([10ad6c0](https://github.com/acc0mplish/GoodGood/commit/10ad6c00f1d0948c4ffff8af030fad201cfc1f3e))
- **ui:** Réorganiser la page de connexion en 3 onglets : Connexion, Trafic et Débogage de l’API ([b18ea41](https://github.com/acc0mplish/GoodGood/commit/b18ea41b755bbef41eeaf9159f677fb885652336))
- **ui:** Ajouter un filtre de type de flux et un badge à la liste des trafics ([4fc6534](https://github.com/acc0mplish/GoodGood/commit/4fc6534967f1c4e56c7c382aa80c62cf52f9bc21))
- **ui:** Ajouter l’affichage du flux SSE et l’affichage des événements en temps réel aux détails du trafic ([c745143](https://github.com/acc0mplish/GoodGood/commit/c745143705f742ce14b576dfc9c52df99d3bc528))
- Ajouter l'historique des connexions récemment terminées et la fin des connexions de groupe à la page des connexions ([8ca3e0b](https://github.com/acc0mplish/GoodGood/commit/8ca3e0bce79e04ee7dcef6978e64e99d9e9d4684))
- **ui:** Modifier les requêtes et les réponses, puis continuer ou interrompre avec les points d’arrêt du trafic ([35491f4](https://github.com/acc0mplish/GoodGood/commit/35491f41a04fbf2f647b2db34db3fdadf3d3bdfc))
- **ui:** Subdiviser le timing du trafic en étapes de proxy et de flux et en motifs de terminaison ([ad1a204](https://github.com/acc0mplish/GoodGood/commit/ad1a20486cd1ce46267d640fec816617a9aaa1d8))
- **ui:** Ajouter un filtre de direction et des instructions de chargement et de troncature de page à la liste des trames WebSocket ([2af844f](https://github.com/acc0mplish/GoodGood/commit/2af844fb018b7065577f98e0b0c4f122be451665))
- **ui:** Ajout d’instructions pour la vérification de l’état de confiance de l’autorité de certification (CA) du trafic et pour le contrôle des captures ([464b18e](https://github.com/acc0mplish/GoodGood/commit/464b18e947c511005dcdc10d07c0b31f849c7513))
- Ajouter des enregistrements de lecture et d’audit par plage de flux de trafic pour l’accès à l’IA ([1d100b8](https://github.com/acc0mplish/GoodGood/commit/1d100b872947dde9e8e2d7e85ac874aaebb6eb0a))
- Ajouter une commande de copie et un affichage du processus client aux instructions de connexion proxy ([52935b8](https://github.com/acc0mplish/GoodGood/commit/52935b86677f38313e5233c61b246ea6d40a0e8b))
- **ui:** Ajouter des paramètres de mise en pause et de limite d’archivage au proxy de trafic ([5bcbdb5](https://github.com/acc0mplish/GoodGood/commit/5bcbdb5a637f5d2c4b14aefe63ff2508ccde979f))
- **ui:** Prend en charge les règles de réécriture du trafic et les réponses simulées locales ([fea822a](https://github.com/acc0mplish/GoodGood/commit/fea822af0f63a0665ef9a2d622e060dc029ef5bd))
- **ui:** Modifier la demande de trafic, la renvoyer et créer une nouvelle demande ([3ba2a6c](https://github.com/acc0mplish/GoodGood/commit/3ba2a6c511b4cfb97de744655fa5bd18b95551c3))

### Corrections

- Remplir les nouveaux champs pour l’initialisation du test de trafic fusionné ([6a49764](https://github.com/acc0mplish/GoodGood/commit/6a497649f8dbd8c69d694926828a3e5fb14e6d17))
- Remplir les nouveaux champs pour l’initialisation du test de trafic IA fusionné ([2421c07](https://github.com/acc0mplish/GoodGood/commit/2421c0764d0ca3f1b3233781dfaa64cc8b65158d))
- Résumer les observations et les tests de Clippy concernant la fonctionnalité de trafic fusionnée ([13b7fdf](https://github.com/acc0mplish/GoodGood/commit/13b7fdfdaa353b73028d2d7d3534bc40fec42add))
- Le chemin alternatif de traduction ne fait pas perdre les espaces réservés aux liens ([76c921e](https://github.com/acc0mplish/GoodGood/commit/76c921ea518c9d20a1a6ae9983964c2621b20c62))
- La date de sortie est calculée selon l’heure de Corée ([10101d1](https://github.com/acc0mplish/GoodGood/commit/10101d15cba2afabc52ab3cf2d6323a8a70d8a27))

## [2027.1.2-6](https://github.com/acc0mplish/GoodGood/compare/v2027.1.2-5...v2027.1.2-6) - 2027-01-02

### Nouvelles fonctionnalités

- **ui:** Ajout d’une fonctionnalité permettant d’exécuter des applications avec un proxy uniquement pour les applications sélectionnées ([ff0fcda](https://github.com/acc0mplish/GoodGood/commit/ff0fcda84082a2eb8310724d2e32869dc3340c74))

## [2027.1.2-5](https://github.com/acc0mplish/GoodGood/compare/v2027.1.2-4...v2027.1.2-5) - 2027-01-02

### Corrections

- **ui:** Détacher les programmes lancés par l’Explorateur Windows au sommet de l’arborescence ([2c5d7c9](https://github.com/acc0mplish/GoodGood/commit/2c5d7c9477291165047cb4ece11087104771a965))

## [2027.1.2-4](https://github.com/acc0mplish/GoodGood/compare/v2027.1.2-3...v2027.1.2-4) - 2027-01-02

### Nouvelles fonctionnalités

- **ui:** Regroupe les applications et les services dans l’arborescence des processus pour afficher les sous-totaux et les nombres ([86769a7](https://github.com/acc0mplish/GoodGood/commit/86769a73d1d8c8e79b6ce262770369a00712ecb4))

### Corrections

- Le site Web permet de consulter l’historique des modifications apportées aux versions, avec les dates et les numéros de version ([61cfc63](https://github.com/acc0mplish/GoodGood/commit/61cfc6324c3cc25665dd2ddf6c9657eb6f42e581)).
- Correction des remarques de Clippy de Rust 1.101 ([9b78602](https://github.com/acc0mplish/GoodGood/commit/9b786020cb72d0d3a5ba7b6d47aa177658cb42b0))
- Faire en sorte que le test du modèle d’audit soit également organisé lors de l’exécution en tant qu’administrateur dans l’environnement CI ([041d122](https://github.com/acc0mplish/GoodGood/commit/041d1220b698b339425d3ab087fa916ea727c4a4))

## [2027.1.2-3](https://github.com/acc0mplish/GoodGood/compare/v2027.1.2-2...v2027.1.2-3) - 2027-01-02

### Corrections

- **Chemins de fichiers et suivi des liens**: À l'ouverture ou à l'écriture des fichiers d'historique et de leur compression, des marqueurs d'alimentation et SMART, des événements de règles, des cibles d'installation, des dossiers de preuves et de l'installateur de mise à jour, les points de réanalyse et les liens physiques sont vérifiés afin qu'un GoodGood ou un installateur élevé n'écrase pas un autre fichier.
- **Fichiers temporaires et chemins de sortie**: L'export EVTX et l'impression PDF choisissent la sortie dans un nouveau dossier au nom imprévisible, et les programmes auxiliaires de l'installateur s'exécutent depuis un dossier dont l'ACL est réservée aux administrateurs.
- **Proxy de trafic**: Les lignes d'en-tête et de blocs ainsi que les trames et messages fragmentés WebSocket ont des limites de taille et des calculs de longueur vérifiés afin qu'un site malveillant n'épuise pas la mémoire ni n'arrête le proxy. Les noms de paramètres de requête sensibles sont masqués quel que soit l'encodage pour cent ou la casse, et les commandes curl copiées citent les valeurs de façon sûre pour PowerShell.
- **Navigateur, audit et IPC**: Les écrans d'audit PowerShell n'utilisent que le chemin des modules système, les journaux d'événements importés que les métadonnées de fournisseur locales, et les rapports de preuves s'ouvrent via un auxiliaire à privilèges standard lorsque GoodGood est élevé. Le pont IA et le service vérifient que le processus qui répond est le même exécutable GoodGood, et un nom de canal de service occupé est réessayé avec une limite.
- **Autres contrôles d'entrée**: `WINDIR` et les chemins de polices de secours, les chemins UNC de la cible `/D` de l'installateur et de la recherche de verrous de fichiers sont validés; les handles `HDROP` déposés et les déclencheurs de formules dans les cellules de liste copiées sont vérifiés. La compilation du site vérifie la signature de l'exécutable portable.

## [2027.1.2-2](https://github.com/acc0mplish/GoodGood/compare/v2027.1.2-1...v2027.1.2-2) - 2027-01-02

### Nouvelles fonctionnalités

- **Menu de fichiers de l'Explorateur**: Sur les PC clients Windows 10 et 11 uniquement, ajoute « Rechercher les processus utilisant ce fichier » au menu contextuel de l'Explorateur pour les fichiers et dossiers et ouvre le chemin sélectionné dans la fenêtre des fichiers utilisés de GoodGood. Windows Server ne reçoit aucune entrée, et désactiver l'option ou désinstaller ne supprime que ce qui a été ajouté pour l'utilisateur actuel. ([#136](https://github.com/acc0mplish/GoodGood/issues/136))
- **Paramètres modifiés**: La vue des paramètres modifiés de la page des réglages ne montre que ceux qui diffèrent de leur valeur par défaut, avec la valeur actuelle, la valeur par défaut et la catégorie ; elle permet d'ouvrir le réglage correspondant ou de réinitialiser un élément ou tous les éléments. ([#137](https://github.com/acc0mplish/GoodGood/issues/137))
- **Raccourcis audio**: Des raccourcis globaux en option coupent tous les microphones en même temps et restaurent l'état précédent de chaque appareil, ou font défiler les appareils de lecture et d'enregistrement par défaut. Le résultat s'affiche dans une notification qui ne vole pas le focus. ([#138](https://github.com/acc0mplish/GoodGood/issues/138))
- **Éditeur de variables d'environnement**: Modifie les variables d'environnement utilisateur et système ainsi que PATH avec validation, sauvegardes automatiques avant l'enregistrement et restauration depuis les sauvegardes. Les variables système ne demandent l'UAC qu'à l'enregistrement, et les nouveaux processus reçoivent la modification. ([#139](https://github.com/acc0mplish/GoodGood/issues/139))
- **Éditeur de fichier hosts**: Modifie le fichier hosts en conservant commentaires, encodage et fins de ligne, valide chaque ligne et crée une sauvegarde automatique avant l'écriture. L'écriture demande l'UAC et signale les modifications externes avant d'écraser. ([#140](https://github.com/acc0mplish/GoodGood/issues/140))
- **Comportement des notifications**: La section Notifications des réglages contrôle le son des notifications, la mise en attente pendant une application plein écran et la durée d'affichage des toasts et bulles. ([#141](https://github.com/acc0mplish/GoodGood/issues/141))
- **Sauvegardes automatiques des paramètres**: Les paramètres sont sauvegardés automatiquement avant un changement de profil, une importation ou une mise à jour, et la page des réglages liste les sauvegardes avec date, raison et version pour les restaurer. ([#142](https://github.com/acc0mplish/GoodGood/issues/142))
- **Indicateur de mise à jour**: Tant qu'une mise à jour est disponible, en téléchargement ou prête, un point circulaire apparaît sur l'icône de la zone de notification et celle des réglages ; les versions ignorées n'affichent pas de point. ([#143](https://github.com/acc0mplish/GoodGood/issues/143))

### Corrections

- **Port du proxy de trafic**: Si le port du proxy de trafic est déjà utilisé, il démarre automatiquement sur le port libre suivant et affiche le port réel.
- **Arbre des processus**: La vue en arbre s'ouvre entièrement déployée par défaut afin que les processus enfants ne soient pas masqués.
- **Santé des hôtes de trafic**: La liste des hôtes s'affiche en tableau aligné et propose un bouton pour revenir d'un hôte sélectionné à tous les hôtes.

## [2027.1.2-1](https://github.com/acc0mplish/GoodGood/compare/v2027.1.1...v2027.1.2-1) - 2027-01-01

### Corrections

- **Affichage de la version**: Les numéros de version affichent la date et l'ordre du lancement du jour (par exemple `2027.1.2-1`), et la vérification des mises à jour ainsi que la détection des versions stables suivent le même format.

## [2027.1.1](https://github.com/acc0mplish/GoodGood/compare/v2027.1.0...v2027.1.1) - 2027-01-01

### Nouvelles fonctionnalités

- **Vue d'ensemble de l'audit de sécurité**: Placez les chiffres de conformité, vulnérables, vérification manuelle et remédiables à côté de la carte Historique et rapports sur une même ligne. La carte affiche le référentiel, la dernière vérification et ses droits, l'évolution de la conformité depuis la précédente et les boutons Enregistrer le rapport, Annuler les actions et Voir l'historique ; l'historique réunit vérifications, actions et rapports enregistrés. ([#123](https://github.com/acc0mplish/GoodGood/issues/123), [#124](https://github.com/acc0mplish/GoodGood/issues/124))
- **Unités de capacité du disque**: Choisissez dans Données et historique l'unité des volumes de disque, de la taille de l'historique enregistré et de l'utilisation par dossier parmi Automatique, MB, MiB, GB et GiB. ([#130](https://github.com/acc0mplish/GoodGood/issues/130))
- **Exceptions de l'audit de sécurité**: Affichez un badge Exception sur les éléments ayant un motif d'exception dans la liste complète et retirez-le lorsque le motif est effacé. ([#128](https://github.com/acc0mplish/GoodGood/issues/128))

### Corrections

- **Actions et sortie de l'audit de sécurité**: Séparez les actions automatiques des éléments à vérifier manuellement dans la revue et indiquez lorsqu'aucun élément n'est sélectionné pour l'application. Retirez le bouton Imprimer et omettez le champ de motif d'exception du rapport HTML lorsqu'il est vide. ([#125](https://github.com/acc0mplish/GoodGood/issues/125), [#126](https://github.com/acc0mplish/GoodGood/issues/126), [#127](https://github.com/acc0mplish/GoodGood/issues/127))
- **Rapport XLSX**: Enregistrez les feuilles Synthèse, Résultats par élément et Historique des actions en texte, omettez les colonnes sans valeur et remplissez les cellules vides avec `-` pour aligner les colonnes. Les images de preuve restent uniquement dans le dossier du rapport et dans HTML, PDF et HWPX.
- **Paramètres et boîtes de dialogue**: Corrigez le titre et la description traduits du raccourci de fermeture forcée dans Démarrage et zone de notification, et faites ouvrir les boîtes de dialogue de l'historique des alertes et de l'instantané de l'état du système. ([#129](https://github.com/acc0mplish/GoodGood/issues/129), [#131](https://github.com/acc0mplish/GoodGood/issues/131), [#135](https://github.com/acc0mplish/GoodGood/issues/135))
- **Processus et trafic**: Réduisez par défaut la liste des threads des détails du processus, retirez sa colonne de nom et limitez sa hauteur avec défilement à l'ouverture. Démarrez le proxy de trafic avec le port enregistré ou par défaut lorsque le champ est vide après l'arrêt. ([#133](https://github.com/acc0mplish/GoodGood/issues/133), [#134](https://github.com/acc0mplish/GoodGood/issues/134))
- **Nettoyage de la page Vue d'ensemble**: Retirez la page Vue d'ensemble de la navigation et du choix de page de départ, et ouvrez sur la page Processus un départ enregistré sur Vue d'ensemble. ([#132](https://github.com/acc0mplish/GoodGood/issues/132))

## [2027.1.0](https://github.com/acc0mplish/GoodGood/compare/v2026.12.5...v2027.1.0) - 2027-01-01

### Nouvelles fonctionnalités

- **Mise à jour portable**: La version portable télécharge automatiquement les nouvelles versions et les installe à la fermeture. Après la mise à jour, elle lance la nouvelle version séparément pour ne pas la transmettre à l'instance existante, et vous pouvez désactiver l'installation automatique à la fermeture dans les Paramètres.
- **Liste et arborescence des processus**: Sélectionnez plusieurs processus et appliquez ensemble Fin de tâche, Mode d'efficacité, Priorité ou Suspendre. Réglez la profondeur de repli automatique de l'arborescence, affichez les totaux des descendants sur les parents repliés et utilisez la recherche exacte, `/regex/` et l'aide des qualificateurs. ([#96](https://github.com/acc0mplish/GoodGood/issues/96), [#101](https://github.com/acc0mplish/GoodGood/issues/101), [#102](https://github.com/acc0mplish/GoodGood/issues/102), [#107](https://github.com/acc0mplish/GoodGood/issues/107))
- **Threads des détails du processus**: Les détails du processus affichent la liste des threads avec l'utilisation processeur, la priorité et l'état de chacun. La fermeture des détails arrête la lecture des threads. ([#112](https://github.com/acc0mplish/GoodGood/issues/112))
- **Moniteurs et zone de notification**: Placez le moniteur de la barre des tâches sur un moniteur secondaire et réglez le contraste du texte, les couleurs et une bande d'arrière-plan. Choisissez pour chaque mesure le nom, la couleur, les décimales, l'alignement et le format utilisé/total, et ajoutez l'utilisation des cœurs P/E/LP E, par moteur GPU et des volumes. Affichez n'importe quelle mesure comme la température, la VRAM, le disque ou la batterie dans l'icône chiffrée de la zone de notification, ainsi que les processus principaux sur le moniteur du bureau et la carte au survol. ([#98](https://github.com/acc0mplish/GoodGood/issues/98), [#104](https://github.com/acc0mplish/GoodGood/issues/104), [#106](https://github.com/acc0mplish/GoodGood/issues/106), [#109](https://github.com/acc0mplish/GoodGood/issues/109), [#110](https://github.com/acc0mplish/GoodGood/issues/110), [#114](https://github.com/acc0mplish/GoodGood/issues/114), [#115](https://github.com/acc0mplish/GoodGood/issues/115))
- **Performances, historique et paramètres**: Choisissez le tableau de bord Vue d'ensemble comme page de départ et ajoutez une carte proportionnelle de la mémoire et le repli des processeurs logiques par type de cœur et groupe de cache L3. Affichez un badge de tendance à la hausse de la mémoire dans la liste des processus de l'historique, consultez les dépendances des services et arrêtez les services dépendants ensemble, et explorez l'utilisation par dossier d'un volume. Enregistrez et changez des profils avec les préréglages Travail, Jeux, Économie d'énergie et Serveur. ([#92](https://github.com/acc0mplish/GoodGood/issues/92), [#97](https://github.com/acc0mplish/GoodGood/issues/97), [#99](https://github.com/acc0mplish/GoodGood/issues/99), [#100](https://github.com/acc0mplish/GoodGood/issues/100), [#103](https://github.com/acc0mplish/GoodGood/issues/103), [#111](https://github.com/acc0mplish/GoodGood/issues/111), [#113](https://github.com/acc0mplish/GoodGood/issues/113))
- **Diagnostic du trafic**: Séparez chaque requête de trafic en résolution de nom, connexion, TLS, première réponse et réception du corps pour montrer le goulot d'étranglement, et transformez les échecs, les 5xx répétés, les réponses lentes et les certificats bientôt expirés en fiches de diagnostic avec preuves et certitude. Résumez le taux d'erreur et la latence P50/P95/P99 par domaine, et enregistrez une référence sans contenu pour juger les changements. Ajoutez les services connus, le masquage des données sensibles, des règles de diagnostic utilisateur, du JSON structuré et des outils d'accès IA en lecture seule. ([#116](https://github.com/acc0mplish/GoodGood/issues/116), [#117](https://github.com/acc0mplish/GoodGood/issues/117), [#118](https://github.com/acc0mplish/GoodGood/issues/118), [#119](https://github.com/acc0mplish/GoodGood/issues/119), [#120](https://github.com/acc0mplish/GoodGood/issues/120), [#121](https://github.com/acc0mplish/GoodGood/issues/121), [#122](https://github.com/acc0mplish/GoodGood/issues/122))
- **Alertes en arrière-plan**: Si une alerte survient alors que la fenêtre est masquée ou réduite, une bulle de la zone de notification s'affiche et ouvre la page Performances au clic. Pendant les heures silencieuses, l'alerte est enregistrée uniquement dans l'historique, sans toast ni bulle. ([#105](https://github.com/acc0mplish/GoodGood/issues/105))

## [2026.12.5](https://github.com/acc0mplish/GoodGood/compare/v2026.12.4...v2026.12.5) - 2026-12-31

### Nouvelles fonctionnalités

- **Accès et actions IA**: La boîte de confirmation des actions IA affiche le temps restant et se ferme à l’expiration, montre la valeur actuelle près du changement et, pour l’arrêt d’un processus, met le focus sur Refuser avec la mention irréversible. Les paramètres d’Accès IA permettent de se reconnecter après un échec et listent les requêtes récentes, et signalent une proposition lorsque GoodGood est masqué. ([#76](https://github.com/acc0mplish/GoodGood/issues/76), [#77](https://github.com/acc0mplish/GoodGood/issues/77), [#78](https://github.com/acc0mplish/GoodGood/issues/78), [#79](https://github.com/acc0mplish/GoodGood/issues/79), [#80](https://github.com/acc0mplish/GoodGood/issues/80), [#84](https://github.com/acc0mplish/GoodGood/issues/84))
- **Liste des processus**: Épinglez des processus en haut ou n’affichez que les épinglés, utilisez des puces de conditions rapides (administrateur, non signé, réseau, règle) pour mettre en évidence ou masquer des lignes, et enregistrez des préréglages nommés de recherche, tri et colonnes. ([#86](https://github.com/acc0mplish/GoodGood/issues/86), [#87](https://github.com/acc0mplish/GoodGood/issues/87), [#94](https://github.com/acc0mplish/GoodGood/issues/94))
- **Inspection des processus**: Un onglet Connexions et sockets rejoint threads, handles, modules, mémoire et environnement et montre les sockets en écoute et connectés du processus. ([#88](https://github.com/acc0mplish/GoodGood/issues/88))
- **Seuils d’usage, zone de notification et alertes**: Définissez au même endroit les seuils d’attention et de danger pour CPU, GPU, mémoire, disque et réseau afin que couleurs du tableau, alertes et lignes des graphiques les partagent, avec une intensité d’accentuation. L’icône de notification choisit la métrique. Les alertes se coupent une heure ou pour la session et proposent d’arrêter le processus principal, d’ajouter une règle ou d’ouvrir une page ; la température CPU choisit entre moyenne et cœur le plus chaud. ([#89](https://github.com/acc0mplish/GoodGood/issues/89), [#90](https://github.com/acc0mplish/GoodGood/issues/90), [#91](https://github.com/acc0mplish/GoodGood/issues/91))
- **Historique et graphiques**: Avec Maj+glisser sur le graphique d’historique, voyez minimum, moyenne, maximum et heures de la plage choisie ainsi que les plages au-dessus du seuil ; activez ou désactivez la grille. ([#93](https://github.com/acc0mplish/GoodGood/issues/93), [#95](https://github.com/acc0mplish/GoodGood/issues/95))
- **Enregistrement des rapports**: Confirmez le chemin final, le contenu et l’inclusion des valeurs d’origine avant l’enregistrement, modifiez le nom du sous-dossier et voyez ensuite l’état et la taille par format, les avertissements de polices manquantes et des boutons pour ouvrir HTML, PDF et HWPX. ([#82](https://github.com/acc0mplish/GoodGood/issues/82), [#83](https://github.com/acc0mplish/GoodGood/issues/83))
- **Tous les canaux de journaux**: Dépliez les canaux illisibles pour voir leurs noms et raisons et accéder aux paramètres de permissions ou relancer en administrateur. ([#81](https://github.com/acc0mplish/GoodGood/issues/81))
- **Site web**: Le site est servi sur GitHub Pages, et la visite de démonstration ajoute les chapitres Accès IA et actions de processus, « Lire ce chapitre seul » et la couverture actuelle. ([#85](https://github.com/acc0mplish/GoodGood/issues/85))

### Corrections

- **Images des rapports HWPX**: Correction des images invisibles dans Hancom Office en ajustant le recadrage, la transparence, le centre de rotation et le nœud de texte vide.
- **Preuves d’écran de l’audit de sécurité**: PC-05 photographie seulement les services en cours de la liste comme liste d’un écran, PC-06 résume le nombre de programmes et les candidats messagerie, PC-09 recadre autour de la case et PC-12 joint un écran d’ouverture de session automatique.
- **Textes du site**: Correction des textes de temps d’attente, comparaison de courbes et statistiques de contribution qui affichaient du code au lieu de nombres.
## [2026.12.4](https://github.com/acc0mplish/GoodGood/compare/v2026.12.3...v2026.12.4) - 2026-12-31

### Nouvelles fonctionnalités

- **Enregistrement des rapports**: Le menu d’enregistrement devient une seule action « Enregistrer le rapport… » qui écrit les rapports HTML, CSV, JSON, PDF, HWPX et XLSX dans le dossier choisi avec les preuves par élément, les écrans joints et capturés, les comparaisons avant/après et les journaux associés. L’enregistrement des preuves en ligne de commande utilise les mêmes formats. ([#71](https://github.com/acc0mplish/GoodGood/issues/71))
- **Filtres des journaux**: Les filtres de canal et de niveau de la page Journaux ajoutent des options « Tout » pour afficher à la fois tous les canaux lisibles, tous les niveaux et les résultats d’audit de sécurité.
- **Accès IA**: Les paramètres peuvent autoriser les clients IA à interroger GoodGood via un serveur MCP en lecture seule sur stdio. Ils peuvent lire les processus, services, éléments de démarrage, l’historique et l’historique des processus, les capteurs matériels et l’espace libre des volumes ; la page des paramètres affiche l’état de la connexion et les commandes de configuration du client. ([#72](https://github.com/acc0mplish/GoodGood/issues/72), [#73](https://github.com/acc0mplish/GoodGood/issues/73), [#74](https://github.com/acc0mplish/GoodGood/issues/74))
- **Actions de processus IA**: Lorsqu’un client IA propose le mode d’efficacité, la priorité (hors temps réel), l’affinité CPU ou l’arrêt d’un seul processus, GoodGood affiche une boîte de confirmation et le pont `--mcp` n’exécute l’action qu’après acceptation. Les deux interrupteurs d’autorisation des paramètres sont désactivés par défaut, et GoodGood revérifie le PID, l’heure de démarrage et le chemin avant l’exécution. ([#75](https://github.com/acc0mplish/GoodGood/issues/75))

### Corrections

- **Icône de la barre des tâches**: Correction de l’icône épinglée dans la barre des tâches qui restait l’ancienne icône après une mise à jour. Au démarrage, les raccourcis épinglés sont actualisés avec l’icône du nouvel exécutable.
## [2026.12.3](https://github.com/acc0mplish/GoodGood/compare/v2026.12.2...v2026.12.3) - 2026-12-30

### Changements incompatibles

- **Service privilégié**: Le protocole du service passe à la version 14 pour transmettre la limite d'utilisation du processeur des règles de processus. Le programme d'installation met à jour le service avec l'application ; si seul l'exécutable portable est remplacé, réinstallez le service privilégié dans Paramètres → Privilèges.

### Nouvelles fonctionnalités

- **Palette de commandes**: Appuyez sur Ctrl+K depuis n'importe quelle page pour rechercher et exécuter des pages, des processus en cours, des services, des ports d'écoute, des réglages et les principales commandes. Utilisez les flèches, Entrée et Échap sans gêner la recherche Ctrl+F. ([#45](https://github.com/acc0mplish/GoodGood/issues/45))
- **Liste des processus**: Le sélecteur de fenêtre permet de désigner une fenêtre à l'écran pour trouver son processus propriétaire. Les processus nouvellement lancés et tout juste terminés sont brièvement mis en évidence ; la colonne des ports d'écoute et les badges d'état du fichier (absent du disque, temporaire non signé) sont affichés. ([#46](https://github.com/acc0mplish/GoodGood/issues/46), [#47](https://github.com/acc0mplish/GoodGood/issues/47), [#55](https://github.com/acc0mplish/GoodGood/issues/55), [#70](https://github.com/acc0mplish/GoodGood/issues/70))
- **Inspection des processus**: S'ouvre dans un panneau ancré sous la liste au lieu d'une boîte de dialogue modale pour comparer les processus. Ajoute l'onglet des variables d'environnement, la lecture audio avec muet et volume, ainsi que le calcul, la copie et un lien de recherche externe du SHA-256 de l'exécutable. ([#48](https://github.com/acc0mplish/GoodGood/issues/48), [#61](https://github.com/acc0mplish/GoodGood/issues/61), [#63](https://github.com/acc0mplish/GoodGood/issues/63), [#64](https://github.com/acc0mplish/GoodGood/issues/64))
- **Règles de processus**: Les règles acceptent une limite d'utilisation du processeur (10–95 %) appliquée par un objet de travail Windows. ([#60](https://github.com/acc0mplish/GoodGood/issues/60))
- **Historique**: Faites glisser sur les courbes pour zoomer sur une plage et utilisez Ctrl+molette ou les touches +/− pour zoomer sur l'axe temporel. La plage zoomée s'applique uniformément aux détails d'un instant et à l'export CSV. ([#50](https://github.com/acc0mplish/GoodGood/issues/50))
- **Performances**: Affiche les valeurs minimales et maximales de la session par capteur avec des boutons de réinitialisation, la liste des processus utilisant le GPU sélectionné et, dans la vue disque, des barres d'utilisation par volume avec alertes d'espace faible. ([#53](https://github.com/acc0mplish/GoodGood/issues/53), [#54](https://github.com/acc0mplish/GoodGood/issues/54), [#66](https://github.com/acc0mplish/GoodGood/issues/66))
- **Disques et appareils**: Les détails du disque ajoutent la copie du résumé SMART et l'historique des changements quotidiens ; la page Appareils diagnostique les paquets DriverStore anciens et en double ainsi que leur espace occupé. ([#67](https://github.com/acc0mplish/GoodGood/issues/67), [#68](https://github.com/acc0mplish/GoodGood/issues/68))
- **Connexions**: Les connexions peuvent être regroupées par application ou processus, et les connexions nouvellement ouvertes sont brièvement mises en évidence. ([#52](https://github.com/acc0mplish/GoodGood/issues/52))
- **Journaux**: Ouvrez plusieurs fichiers .evtx fusionnés par ordre chronologique, changez le fuseau horaire affiché et enregistrez des préréglages de filtre. Les journaux texte ajoutent une liste divisée des lignes correspondantes, des signets de ligne et plusieurs surligneurs. ([#56](https://github.com/acc0mplish/GoodGood/issues/56), [#57](https://github.com/acc0mplish/GoodGood/issues/57))
- **Trafic**: Importez des fichiers .har pour une consultation hors ligne, rejouez des requêtes et comparez les en-têtes et corps de deux requêtes. ([#58](https://github.com/acc0mplish/GoodGood/issues/58))
- **Conteneurs**: Les conteneurs sont regroupés par projet Compose, et un panneau de détails en lecture seule affiche ports, montages, réseaux, politique de redémarrage et utilisation récente. ([#59](https://github.com/acc0mplish/GoodGood/issues/59))
- **Alertes et bureau**: Ajoute des alertes de seuil de ressources avec durée minimale et un historique des alertes, une minuterie de maintien en éveil et le masquage automatique du moniteur de bureau pendant une application plein écran. Le raccourci global facultatif pour fermer immédiatement l'application au premier plan est désactivé par défaut. ([#51](https://github.com/acc0mplish/GoodGood/issues/51), [#62](https://github.com/acc0mplish/GoodGood/issues/62), [#49](https://github.com/acc0mplish/GoodGood/issues/49), [#69](https://github.com/acc0mplish/GoodGood/issues/69))
- **Instantané de l'état du système**: Comparez un instantané de référence à l'état actuel pour voir les éléments de démarrage, services, ports d'écoute et processus ajoutés, supprimés ou modifiés, et enregistrez ou chargez les instantanés au format JSON. ([#65](https://github.com/acc0mplish/GoodGood/issues/65))

### Corrections

- **Rapport d'audit**: L'enregistrement et l'impression incluent les écrans joints et les captures Windows, et les actions d'enregistrement sont réunies dans un seul menu. Les éléments vulnérables et à vérification manuelle acceptent un motif d'exception ; le blocage de l'impression et le retour depuis la vue d'un élément de journal sont corrigés.
- **Images de preuve**: Le filigrane est réduit à trois marques en diagonale ; les boîtes de dialogue d'enregistrement s'affichent au-dessus de la fenêtre principale et fonctionnent au second enregistrement.
- **Revue des actions**: La boîte de dialogue de revue des actions est 30 % plus large pour laisser plus de place à la liste et aux valeurs avant/après.

## [2026.12.2](https://github.com/acc0mplish/GoodGood/compare/v2026.12.1...v2026.12.2) - 2026-12-29

### Nouvelles fonctionnalités

- **Page Appareils**: Affiche par type les appareils connectés, les problèmes de pilote et les informations sur la carte mère, le BIOS, le processeur et les modules de mémoire, et compare les débits actuels et pris en charge de l'USB et du PCIe pour signaler les connexions lentes. Vous pouvez filtrer et trier les éléments, ouvrir le Gestionnaire de périphériques et copier les identifiants matériels. ([#35](https://github.com/acc0mplish/GoodGood/issues/35), [#36](https://github.com/acc0mplish/GoodGood/issues/36), [#37](https://github.com/acc0mplish/GoodGood/issues/37), [#38](https://github.com/acc0mplish/GoodGood/issues/38))
- **Structure et historique des appareils**: Affiche les contrôleurs, concentrateurs, ports et appareils sous forme d'arborescence, ainsi que les ports USB vides et l'historique des déconnexions des périphériques de stockage externes. L'historique se règle dans les Paramètres, est conservé 30 jours et permet d'aller au même appareil dans les pages Performances et Journaux. ([#40](https://github.com/acc0mplish/GoodGood/issues/40))
- **Export de la liste des appareils**: Enregistre la liste des appareils en CSV ou HTML et affiche ou enregistre la même liste sur les serveurs sans interface avec `--cli devices`. Les numéros de série, adresses Bluetooth, noms d'ordinateur et noms donnés par l'utilisateur sont omis par défaut. ([#39](https://github.com/acc0mplish/GoodGood/issues/39))
- **Remédiation des contrôles**: Depuis le menu ou les détails d'un élément d'audit, une fenêtre de revue permet d'appliquer ou d'annuler la correction de cet élément seul. La fonction de remédiation est incluse par défaut dans les versions distribuées. Les éléments vérifiés manuellement peuvent aussi être corrigés après confirmation d'un avertissement. ([#34](https://github.com/acc0mplish/GoodGood/issues/34), [#43](https://github.com/acc0mplish/GoodGood/issues/43))
- **Export et import des paramètres**: Exporte et importe dans un fichier `.json` les paramètres et la disposition des écrans modifiés, aussi en ligne de commande. Les changements s'appliquent à l'écran actuel dès la fin de l'import. ([#18](https://github.com/acc0mplish/GoodGood/issues/18))
- **Emplacements de démarrage**: Affiche les tâches planifiées et les emplacements de démarrage automatique avancés comme RunOnce, Winlogon, AppInit_DLLs et les options d'exécution d'image en lecture seule. ([#20](https://github.com/acc0mplish/GoodGood/issues/20), [#32](https://github.com/acc0mplish/GoodGood/issues/32))
- **Gestion de l'historique**: Exporte l'historique du système et des processus de la période choisie en deux fichiers CSV et compresse en arrière-plan les fichiers des jours précédents pour réduire l'usage du disque. ([#21](https://github.com/acc0mplish/GoodGood/issues/21), [#33](https://github.com/acc0mplish/GoodGood/issues/33))
- **Signatures et vidages mémoire**: Affiche l'état de la signature numérique de l'exécutable dans le tableau et les détails des processus, et permet de créer et enregistrer des vidages mémoire de processus. ([#19](https://github.com/acc0mplish/GoodGood/issues/19), [#22](https://github.com/acc0mplish/GoodGood/issues/22))
- **Services et détails réseau**: Distingue les pilotes du noyau dans la page Services et affiche la longueur du préfixe de sous-réseau, la passerelle par défaut et les serveurs DNS dans les détails réseau. Les disques iSCSI affichent le bon type de connexion. ([#23](https://github.com/acc0mplish/GoodGood/issues/23), [#30](https://github.com/acc0mplish/GoodGood/issues/30), [#31](https://github.com/acc0mplish/GoodGood/issues/31))
- **Collecte pendant la veille**: Arrête la collecte pendant la veille moderne et la reprend dès le réveil. Elle ne s'arrête pas dans les sessions Bureau à distance. ([#17](https://github.com/acc0mplish/GoodGood/issues/17))
- **Paramètres et textes d'aide**: Place les cartes de paramètres sur deux colonnes dans les fenêtres larges et raccourcit les longs textes d'aide, les détails passant dans les infobulles. ([#1](https://github.com/acc0mplish/GoodGood/issues/1), [#2](https://github.com/acc0mplish/GoodGood/issues/2))

- **Formats du rapport d'audit**: Enregistre les résultats de l'audit de sécurité dans six formats — HTML, JSON, CSV, PDF, HWPX et XLSX — et les imprime. Les rapports peuvent inclure des images de preuve par élément et des captures jointes ou prises, et reprennent les couleurs et la structure du rapport HTML. Choisir Pretendard ou Freesentation dans l'option Police des paramètres applique la même police à l'écran et aux rapports.
### Corrections

- **Navigation entre écrans**: Ajoute un bouton Vue d'ensemble dans la vue des éléments d'audit et permet à la page Journaux de revenir à sa vue principale par le sélecteur de vues après l'ouverture d'un élément. ([#41](https://github.com/acc0mplish/GoodGood/issues/41), [#42](https://github.com/acc0mplish/GoodGood/issues/42))
- **Service privilégié**: Renforce la vérification de l'appelant et le traitement du nettoyage et de la récupération du service. ([#10](https://github.com/acc0mplish/GoodGood/issues/10))
- **Capteurs du noyau**: Corrige le gel de tout le système lors de la détection des capteurs sur certaines cartes mères et la mauvaise taille du tableau AMD SMU. ([#5](https://github.com/acc0mplish/GoodGood/issues/5), [#11](https://github.com/acc0mplish/GoodGood/issues/11))
- **Disques sans réponse**: Corrige le fait qu'un disque sans réponse arrêtait toute la collecte. ([#8](https://github.com/acc0mplish/GoodGood/issues/8))
- **Fenêtres et fermeture**: Corrige l'état sans réponse à la fermeture avec une fenêtre ouverte, l'augmentation des handles lorsque le compositeur du bureau est arrêté et la boîte de dialogue de fichiers cachée qui bloquait la fenêtre principale. ([#7](https://github.com/acc0mplish/GoodGood/issues/7), [#24](https://github.com/acc0mplish/GoodGood/issues/24), [#25](https://github.com/acc0mplish/GoodGood/issues/25))
- **Démarrage élevé et sessions non interactives**: Corrige l'arrêt anormal dans les sessions sans bureau et l'impossibilité d'ouvrir des dossiers ou des documents lors du lancement d'une nouvelle tâche avec les droits administrateur. ([#6](https://github.com/acc0mplish/GoodGood/issues/6), [#15](https://github.com/acc0mplish/GoodGood/issues/15))
- **Redémarrage du service**: Redémarre automatiquement le service après un arrêt inattendu et empêche l'ancien service de revenir pendant une mise à jour ou une désinstallation. ([#16](https://github.com/acc0mplish/GoodGood/issues/16))
- **Collecte réseau par processus pour plusieurs utilisateurs**: Corrige les interruptions mutuelles de la collecte réseau par processus lorsque plusieurs utilisateurs exécutent GoodGood en administrateur. ([#14](https://github.com/acc0mplish/GoodGood/issues/14))
- **Affichage des programmes de démarrage**: Corrige les entrées masquées après des éléments très longs et la troncature des grandes valeurs et des longs chemins de commande. ([#12](https://github.com/acc0mplish/GoodGood/issues/12))
- **Confidentialité des journaux de diagnostic et des fichiers de paramètres**: Évite que les noms de compte, noms d'ordinateur et numéros de série d'appareils restent dans les chemins des journaux de diagnostic et les fichiers d'export/import des paramètres. ([#13](https://github.com/acc0mplish/GoodGood/issues/13), [#18](https://github.com/acc0mplish/GoodGood/issues/18))
- **Affichage matériel**: Corrige l'absence de températures sur certains disques NVMe et SATA et le ventilateur arrêté d'une carte graphique affiché à 0 tr/min. ([#27](https://github.com/acc0mplish/GoodGood/issues/27), [#28](https://github.com/acc0mplish/GoodGood/issues/28), [#29](https://github.com/acc0mplish/GoodGood/issues/29))
- **État réseau des processus**: Affiche la raison lorsque la collecte réseau par processus échoue et reprend la collecte dès qu'un créneau de session de trace se libère. ([#26](https://github.com/acc0mplish/GoodGood/issues/26))
- **Export de la liste des appareils**: Aligne les groupes d'appareils et les nombres entre l'écran, les fichiers enregistrés et la sortie en ligne de commande; inscrit l'heure de lecture et le modèle Bluetooth dans les fichiers enregistrés; et ne juge pas la vitesse de la mémoire sur les machines virtuelles. ([#36](https://github.com/acc0mplish/GoodGood/issues/36), [#37](https://github.com/acc0mplish/GoodGood/issues/37), [#39](https://github.com/acc0mplish/GoodGood/issues/39), [#40](https://github.com/acc0mplish/GoodGood/issues/40))
- **Import des paramètres, démarrage et export de l'historique**: Applique immédiatement les paramètres importés à l'écran actuel, maintient les recherches de programmes de démarrage dans la limite de temps sur les chemins réseau et échange ensemble les deux fichiers d'export de l'historique. ([#18](https://github.com/acc0mplish/GoodGood/issues/18), [#20](https://github.com/acc0mplish/GoodGood/issues/20), [#32](https://github.com/acc0mplish/GoodGood/issues/32), [#33](https://github.com/acc0mplish/GoodGood/issues/33))
- **Sécurité des dépendances**: Met à jour heapless, serde_json et url vers des versions corrigeant les avis de sécurité. ([#9](https://github.com/acc0mplish/GoodGood/issues/9))
- **Captures de preuve de l'audit**: Prend automatiquement les captures Windows des éléments PC-06, PC-07, PC-09, PC-10, PC-13, PC-14 et PC-17, et centre la ligne sélectionnée dans les listes.
- **Mises à jour**: La vérification et le téléchargement des mises à jour se connectent directement à GitHub et les réglages de proxy d'accélération ont été supprimés. Si les informations de mise à jour sont introuvables, un message explicatif s'affiche à la place d'une erreur HTTP.
- **Port du proxy de trafic**: Le champ de port lit désormais correctement le port à partir d'une adresse (`127.0.0.1:8080`) ou d'anciennes valeurs enregistrées, et le port par défaut passe à 4663. N'importe quel port entre 1 et 65535 peut être utilisé.

### Limitations connues

- **Remédiation des vulnérabilités**: La remédiation ne modifie et n'annule que des paramètres de sécurité; elle n'installe pas de mises à jour Windows. L'application et l'annulation n'ont pas encore été testées sur un vrai serveur ou une machine virtuelle. ([#34](https://github.com/acc0mplish/GoodGood/issues/34))
- **Page Appareils**: Les notifications réelles de connexion et de retrait, l'historique des déconnexions après veille ou débranchement et le jugement de vitesse sur des machines virtuelles et du matériel varié doivent encore être vérifiés dans un vrai environnement. ([#40](https://github.com/acc0mplish/GoodGood/issues/40))
- **Windows Server**: Les pages Audit, Journaux et Appareils n'ont été testées que sous Windows 11. Windows Server et les environnements de domaine ne sont pas encore testés.
- **Docker dans WSL**: Les moteurs Docker exécutés dans WSL ne sont pas affichés.

## 2026.12.1 - 2026-12-27

### Nouvelles fonctionnalités

- **Page Journaux**: Affiche les journaux d’événements Windows sous forme d’événements clés, de groupes ou de liste complète. Filtre par niveau, période, ID, source et texte, ou par intervalle sur les barres de temps. GoodGood lit seulement les journaux. ([1d29137](https://github.com/acc0mplish/GoodGood/commit/1d29137cd36fb7dc4836eb566763fe1695a8bd84))
- **Explication des événements**: La sélection d’un événement affiche son message, ses champs, son XML et la signification des codes d’erreur. Les comptes et adresses du journal de sécurité restent masqués jusqu’à leur affichage explicite. ([7bef317](https://github.com/acc0mplish/GoodGood/commit/7bef317ad4e9c129bac6690441c67df50901e4e0))
- **Événements en direct et fichiers journaux**: Affiche les nouveaux événements en direct. Ouvre les fichiers `.evtx` enregistrés, les journaux d’installation de Windows et les journaux texte, et enregistre les événements au format CSV ou `.evtx`. ([ed9d3c4](https://github.com/acc0mplish/GoodGood/commit/ed9d3c4105090362e32d6af8f642ee958d9c4c43), [5d4bde9](https://github.com/acc0mplish/GoodGood/commit/5d4bde92914b37524bec01e69055e1cebce05986), [4676ea4](https://github.com/acc0mplish/GoodGood/commit/4676ea4b237667cd44f6ee037180dc578b252e54))
- **Afficher les journaux associés**: Ouvre directement les événements associés à un service, à un processus ou à un élément de l’audit de sécurité. ([1fe12d0](https://github.com/acc0mplish/GoodGood/commit/1fe12d02f6b92098476f37b2382db63dbcf6bfc0))
- **Page Audit de sécurité**: Vérifie 64 éléments pour Windows Server ou 18 éléments pour PC selon les critères KISA 2026. Les paramètres sont seulement lus. Si des droits d’administrateur sont nécessaires, GoodGood redémarre et poursuit l’audit. ([85fed03](https://github.com/acc0mplish/GoodGood/commit/85fed0353a346f44b412952b40d8ac1f5e2f4fc4), [637bdee](https://github.com/acc0mplish/GoodGood/commit/637bdee96849f083d22c15c4c3022911d9d512bd))
- **Enregistrer les preuves**: Enregistre les résultats sous forme d’image par élément, d’écrans de paramètres Windows, de résumé des journaux associés, de rapports HTML et CSV et de liste SHA-256. Les images affichent le nom de l’ordinateur et l’heure dans une barre de titre ou un filigrane. ([d365c81](https://github.com/acc0mplish/GoodGood/commit/d365c816d80580914cdbfaee6e19a9a8c5b21988), [a2102ce](https://github.com/acc0mplish/GoodGood/commit/a2102ce71ab9ad67a371e3daf4dc1c6b91ab13b2), [576f903](https://github.com/acc0mplish/GoodGood/commit/576f903a649fc6f74665983a0589ff027df34c09), [3e9c5ac](https://github.com/acc0mplish/GoodGood/commit/3e9c5ac2a0acd832bc1dc67d79b31b83e142a72d))
- **Vue Trafic**: La page Connexions affiche les requêtes et réponses HTTP, HTTPS et WebSocket qui passent par le proxy de GoodGood et les exporte au format HAR. La liste des connexions propose de nouveaux filtres et détails. ([0604501](https://github.com/acc0mplish/GoodGood/commit/06045010837245a366a17a47f397b9efc0580c5a))
- **Ligne de commande**: `goodgood.exe --cli` donne accès, sur les serveurs sans bureau, au résumé du système, aux processus, aux services, aux connexions, aux applications de démarrage et à l’audit de sécurité. ([0604501](https://github.com/acc0mplish/GoodGood/commit/06045010837245a366a17a47f397b9efc0580c5a))
- **Page Conteneurs**: Affiche l’état et l’utilisation des conteneurs Docker en lecture seule. Cette page s’active dans les paramètres. ([66bf2ef](https://github.com/acc0mplish/GoodGood/commit/66bf2efc368f9bc844f51acc1bc24379a42127d9))
- **Inspecter le processus**: Affiche les threads, handles, modules et la mémoire d’un processus. ([6d8153c](https://github.com/acc0mplish/GoodGood/commit/6d8153ced4b578fb49eaa684454e417f2875890b))
- **Règles par application**: Les règles définissent l’affinité processeur, la réservation de cœurs, le mode de gestion de l’alimentation et le blocage de la mise en veille. Le mode d’alimentation d’origine est rétabli à la fermeture de l’application. ([4805b5b](https://github.com/acc0mplish/GoodGood/commit/4805b5be46afbbf7e95ee88a68e1fbb10979fa2c), [b3fffe4](https://github.com/acc0mplish/GoodGood/commit/b3fffe41a5734dcf512f99e064d74f7b3e7a3889))
- **Aperçu et événements des règles**: Affiche le résultat d’une règle avant son application, puis l’historique des applications. L’application se choisit parmi les programmes installés, les fichiers ou les dossiers. ([681f50f](https://github.com/acc0mplish/GoodGood/commit/681f50f9fa61982a0b387c3306ba9aaa601a7373), [609987a](https://github.com/acc0mplish/GoodGood/commit/609987a6f3c27c6029aeea71c7324da97d15b0f6))
- **Conditions de recherche**: Filtre les processus, services, connexions et autres listes par champ, unité de taille et intervalle. Les conditions se combinent avec and, or et des parenthèses. ([5ef1604](https://github.com/acc0mplish/GoodGood/commit/5ef16046ff5fdcf1eeead6d3d8b92e645fb87c6f), [3821627](https://github.com/acc0mplish/GoodGood/commit/3821627de61c511d0269a414a5210ba07c511266))
- **Copie**: Le menu Autres actions copie la liste visible sous forme de tableau. Les menus de ligne copient les noms, chemins, lignes de commande et autres valeurs. ([a1c6d8f](https://github.com/acc0mplish/GoodGood/commit/a1c6d8f57b7e25fa453467af47c29e8e969fe77e), [c8d7b09](https://github.com/acc0mplish/GoodGood/commit/c8d7b0976be0996dfd9f992e77a0498aa36afd16))
- **Nouvelle icône**: L’icône et le logo de l’application changent. L’icône de la zone de notification utilise le nouveau logo par défaut, et un style déjà choisi est conservé. ([5bb5cda](https://github.com/acc0mplish/GoodGood/commit/5bb5cda81896a9d3c6250b11c831e51c645dbe1d), [78323f8](https://github.com/acc0mplish/GoodGood/commit/78323f8340f7a2a9e13691bcca4685be07960d41))
- **Page Paramètres**: Les fenêtres larges affichent les cartes de paramètres sur deux colonnes. ([10da8ce](https://github.com/acc0mplish/GoodGood/commit/10da8ce5429b8bc1c3e2cd0e409a6e299746e749))

### Limitations connues

- **Correction des vulnérabilités**: Cette version prend en charge seulement l’audit et les preuves. Elle ne contient pas la fonction qui modifie les paramètres pour corriger les vulnérabilités.
- **Windows Server**: L’audit de sécurité et la page Journaux ont été testés seulement sous Windows 11. Ils n’ont pas encore été testés sous Windows Server ni dans un domaine.
- **Docker dans WSL**: Les moteurs Docker exécutés dans WSL ne sont pas affichés.

### Autres changements

- **Origine et licence**: GoodGood est une version modifiée d’[Argus](https://github.com/Ray-lea/Argus). Il est distribué sous AGPL-3.0-or-later, la même licence que l’original.
