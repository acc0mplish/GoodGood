# Journal des modifications

[한국어](ko-KR.md) · [English](en-US.md) · [Español](es-ES.md) · [Deutsch](de-DE.md) · [日本語](ja-JP.md) · **Français** · [Русский](ru-RU.md)

Modifications visibles par les utilisateurs dans chaque version de GoodGood. Les numéros de version suivent le format 2026.11.0 : l’année, le mois et l’ordre de la version dans le mois. Ce fichier est traduit du [journal des modifications en coréen](ko-KR.md), auquel il correspond entrée par entrée.

## [2026.12.0](https://github.com/acc0mplish/GoodGood/compare/v2026.11.0...v2026.12.0) - 2026-12-27

### Changements incompatibles

- **Service privilégié**: Le protocole du service a changé. Tant que le service n’est pas mis à jour dans les paramètres, les règles s’exécutent avec les droits de GoodGood. ([d06798c](https://github.com/acc0mplish/GoodGood/commit/d06798c7e9340aaaa52dae5ad6ba9bc650fbcfdb))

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

### Corrections

- **Détails du disque**: Si le système plante pendant la lecture d’un disque, la lecture automatique s’arrête dès le démarrage suivant. « Lire à nouveau » relance la lecture. ([1f3bb5a](https://github.com/acc0mplish/GoodGood/commit/1f3bb5a0360fc32c66899e04011e23786123c5d5))
- **Conseils**: Un encadré de conseils replié ne réapparaît plus après un redémarrage. ([15d3c4a](https://github.com/acc0mplish/GoodGood/commit/15d3c4a841f55c7e2ed3e9bd23310793bc0ea8e1))

### Limitations connues

- **Correction des vulnérabilités**: Cette version prend en charge seulement l’audit et les preuves. Elle ne contient pas la fonction qui modifie les paramètres pour corriger les vulnérabilités.
- **Windows Server**: L’audit de sécurité et la page Journaux ont été testés seulement sous Windows 11. Ils n’ont pas encore été testés sous Windows Server ni dans un domaine.
- **Docker dans WSL**: Les moteurs Docker exécutés dans WSL ne sont pas affichés.

## 2026.11.0 - 2026-11-20

### Changements incompatibles

- L’identifiant devient `dev.goodgood.taskmanager` : les paramètres, l’historique et le cache de la version précédente ne sont plus lus. ([95837de](https://github.com/acc0mplish/GoodGood/commit/95837de59af3b8a09dccb2cda8227b711465f275))
- La licence passe d’AGPL-3.0-or-later à Apache-2.0, et l’identifiant du paquet winget devient acc0mplish.GoodGood. ([d12709b](https://github.com/acc0mplish/GoodGood/commit/d12709bb0b226c299c853eec18d05d0769c239c2))

### Nouvelles fonctionnalités

- Le projet est renommé GoodGood, et le coréen devient la langue source ([95837de](https://github.com/acc0mplish/GoodGood/commit/95837de59af3b8a09dccb2cda8227b711465f275))
- Nouvelle licence Apache License 2.0, et l’adresse du dépôt déménage vers acc0mplish ([d12709b](https://github.com/acc0mplish/GoodGood/commit/d12709bb0b226c299c853eec18d05d0769c239c2))
- Les barres de défilement se masquent automatiquement à la manière des superpositions de Windows 11 ([baf1ffc](https://github.com/acc0mplish/GoodGood/commit/baf1ffca6c47f9cccc34638e127bf2b4ecbe5bd2))
- Les versions adoptent le schéma YYYY.MM.N ([d8db761](https://github.com/acc0mplish/GoodGood/commit/d8db76133d4b638363257bb62c63decc0053bf88))

### Corrections

- Le site web se compile même avec une liste de sponsors vide ([f9c2c50](https://github.com/acc0mplish/GoodGood/commit/f9c2c5007fa716153c7f454901fff8a3f97a505d))
