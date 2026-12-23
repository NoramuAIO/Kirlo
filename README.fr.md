<div align="center">

<img width="128" height="128" alt="Logo de Kirlo" src="assets/brand/kirlo-preview.png" />

# Kirlo

### Un environnement de bureau moderne inspiré de macOS pour Windows 10 et 11 : Dock, Barre de menus, Menu Démarrer, Centre de contrôle, Centre de notifications et sélecteurs de fenêtres

[![Plateforme](https://img.shields.io/badge/Windows-10%20%2F%2011%20(x64)-0078D6?style=flat-square&logo=windows)](https://github.com/NoramuAIO/Kirlo/releases)
[![Technologie](https://img.shields.io/badge/Construit%20avec-Rust%20%2B%20Tauri-dea584?style=flat-square&logo=rust)](Cargo.toml)
[![Fork de Muelle](https://img.shields.io/badge/Fork%20de-crafter--station%2FMuelle-6e5494?style=flat-square&logo=github)](https://github.com/crafter-station/Muelle)
[![Licence : MIT](https://img.shields.io/badge/Licence-MIT-2ea44f?style=flat-square)](LICENSE)

[English](README.md) · [Español](README.es.md) · **Français**

[Nouveautés de Kirlo](#-nouveautés-dans-kirlo) · [Dock et Barre de menus](#-fonctionnalités-principales-du-dock-et-de-la-barre-de-menus) · [Installation](#-installation) · [Compiler depuis les sources](#-compiler-depuis-les-sources) · [Configuration en direct](#-configuration-en-direct-par-surface) · [Confidentialité](#-confidentialité) · [Crédits](#-crédits-et-licence)

</div>

> **Avis de fork indépendant :** **Kirlo** est un fork indépendant de **[Muelle](https://github.com/crafter-station/Muelle)** par **[crafter-station](https://github.com/crafter-station)** (Licence MIT). Il est maintenu de manière autonome avec sa propre feuille de route, son identité et ses versions, et n'est ni affilié ni approuvé par le projet Muelle d'origine.
> Kirlo conserve l'architecture native DirectComposition/Direct2D et la légèreté de Muelle (en portant sélectivement les correctifs jusqu'à `v0.1.48`–`v0.1.49`), tout en l'étendant en un shell Windows complet doté de son propre Menu Démarrer, Centre de contrôle, Centre de notifications et de concentration, Alt+Tab / Win+Tab personnalisés, widgets de Dock modulables et tableau de bord interactif d'utilisation de l'IA.

---

## ✨ Nouveautés dans Kirlo

Au-delà du dock et de la barre de menus de Muelle, Kirlo unifie les surfaces essentielles du bureau Windows en Rust natif accéléré par GPU :

| Surface | Points forts |
| :--- | :--- |
| **Menu Démarrer personnalisé** | Hook clavier bas niveau pour la touche `Win` sur un thread dédié haute priorité (fiable avec les apps et jeux plein écran), classement par fréquence d'utilisation, recherche dans les Paramètres Windows, gestion complète du clavier/IME et de `Ctrl+A`, cartes et widget de catégories, catégories personnalisées et masquables, barre épinglée défilable et plafonnée, désinstallation directe, titres/icônes des jeux `.url` Steam, surveillance en temps réel du Menu Démarrer et migration automatique des mises à jour versionnées. |
| **Centre de contrôle et Mixeur de volume** | Paramètres rapides en verre dépoli (`Win+A`, `Ctrl+Win+V`) avec boutons Wi-Fi et Bluetooth adaptés au matériel, curseurs de volume lissés sur GPU, sélecteur de sortie audio et **mixeur de volume par application**. |
| **Centre de notifications, Calendrier et Concentration** | Bannières de notification personnalisées (`notificationsCustomToasts`) avec boutons interactifs `<action>` (ex. **Ignorer** / **Répéter** pour les alarmes et minuteurs Horloge via UI Automation), suppression des bannières natives, calendrier complet avec vue mois/années et minuteur de concentration intégré. |
| **Alt+Tab et Win+Tab personnalisés** | Sélecteur Alt+Tab composé par GPU préservant l'état maximisé des fenêtres sans les réduire, et vue des tâches Win+Tab permettant de changer de bureau virtuel et de déplacer des fenêtres entre bureaux. |
| **Widgets du Dock et placement flexible** | Carte météo (icônes vectorielles Meteocons de Bas Milius, en-tête animé et prévisions glissantes sur 24 h), horloge du Dock et icônes d'état (Centre de contrôle, Son, Réseau, Bluetooth, Batterie, Recherche, Vue des tâches, Widgets, Notifications) plaçables dans la Barre de menus ou sur 4 emplacements du Dock (`farLeft`, `dockLeft`, `dockRight`, `farRight`). |
| **Tableau de bord d'utilisation IA** | Suivi des quotas **Claude Code**, **Codex**, **OpenCode Go**, **Z.ai GLM Coding Plan**, **Gemini CLI** et **Antigravity** indépendamment dans la Barre de menus et/ou le Dock, en mode compact ou détaillé avec graphiques d'historique Direct2D. |
| **Ergonomie du bureau** | Ancrage collé au bord de l'écran lorsque des widgets s'ouvrent alors que le Dock ou la Barre de menus est masqué, réservation optionnelle de l'espace de travail en mode *Toujours visible* (`dockReserveSpace`), filtrage des installateurs/hôtes système dans le Dock (`dockHideSystemHosts`), capsule multimédia compacte sous les aperçus, panneau d'icônes cachées avec clic gauche/droit natif et option `runAsAdmin` pour les jeux lancés en administrateur. |
| **Paramètres organisés avec recherche** | Application Paramètres Tauri réorganisée par catégories avec recherche instantanée, enregistrement en direct et **10 langues** (anglais, turc, espagnol, français, chinois simplifié, hindi, arabe, bengali, portugais et russe). |

---

## 🧩 Fonctionnalités principales du Dock et de la Barre de menus

Héritées et enrichies depuis **[Muelle](https://github.com/crafter-station/Muelle)** :

- **Dock effet verre** avec agrandissement fluide au survol et placement **en bas, à gauche ou à droite**.
- **Gestion des applications** : lancer, épingler, réorganiser, regrouper des applications épinglées en dossiers, glisser-déposer des fichiers sur des apps, Téléchargements ou la Corbeille, et accéder aux Jump Lists Windows par clic droit.
- **Aperçus en direct et effet Génie** : survolez une application multi-fenêtres pour prévisualiser et basculer entre ses fenêtres ; les fenêtres réduites se replient avec l'animation Génie ou restent en miniatures en direct dans le Dock.
- **Modes de visibilité** : **Toujours visible** (avec réservation optionnelle pour les fenêtres maximisées), **Automatique** (masquage fluide à vitesse réglable) ou **Intelligent** (se masque uniquement lorsqu'une fenêtre active passe dessous).
- **Apparence et fonds d'écran** : suivre Windows ou choisir Clair, Sombre, Verre dépoli, Transparent ou Liquid Glass, couleurs/opacité personnalisées lors du masquage et galerie de fonds d'écran avec rotation automatique.
- **Barre de menus supérieure** : nom de l'application active, horloge, réseau (Ethernet ouvre `ms-settings:network-ethernet`), volume et médias à la molette, moniteur système (CPU, mémoire, réseau), indicateurs micro/caméra, icônes cachées, niveau de batterie d'accessoires sans fil compatibles et prise en charge multi-écrans.
- **Mascottes pixel-art animées** : Père Noël, crabe de Claude, chat, renard, capybara, mochi et personnage féminin réagissant aux événements système, à l'utilisation IA, à la batterie et aux rappels de pause.
- **Lancement fiable et icônes toujours à jour** : préserve le dossier de travail (`WorkingDirectory`), les arguments et la casse disque des raccourcis `.lnk` (corrigeant OBS Studio, Epic Games Launcher, etc.), avec cache d'icônes `WDI5` sensible à la taille, à l'horodatage, aux raccourcis et aux paquets MSIX.

> L'effet Génie est **activé par défaut** et peut être désactivé dans **Paramètres → Fenêtres**. Lorsqu'il est actif, Kirlo désactive temporairement les transitions natives de réduction et les rétablit à la fermeture.

---

## 📦 Installation

### Installateur direct (recommandé)

1. Téléchargez la dernière version de **`Kirlo_1.0.0_x64-setup.exe`** (ou **`Kirlo-Setup.exe`**) depuis [Releases](https://github.com/NoramuAIO/Kirlo/releases) (ou compilez-la localement avec `.\scripts\build-installer.ps1`).
2. Lancez l'installateur sur **Windows 10 (version 1903 ou ultérieure)** ou **Windows 11 (64 bits)**. L'installation se fait par utilisateur sans droits administrateur.
3. Les versions communautaires n'étant pas signées commercialement, Windows SmartScreen peut afficher un avertissement : cliquez sur **Informations complémentaires → Exécuter quand même**.
4. Lancez **Kirlo** depuis le Menu Démarrer puis faites un clic droit sur le Dock ou la Barre de menus pour ouvrir les **Paramètres**.

### Manifestes WinGet

Les manifestes WinGet validés pour `NoramuAIO.Kirlo` sont disponibles dans `packaging/winget/manifests/n/NoramuAIO/Kirlo/` :

```powershell
# Installer depuis le dossier local de manifestes (nécessite l'option manifestes locaux dans winget)
winget install --manifest packaging/winget/manifests/n/NoramuAIO/Kirlo/1.0.0
```

Une fois soumis et indexé dans `microsoft/winget-pkgs`, Kirlo pourra également s'installer avec :

```powershell
winget install NoramuAIO.Kirlo
```

> **Astuce pour les jeux plein écran en administrateur :** Si vous jouez à des titres exécutés en mode administrateur (comme certains jeux avec anti-cheat) et souhaitez que la touche `Win` ouvre toujours le Menu Démarrer de Kirlo, activez **Paramètres → Système → Exécuter en tant qu'administrateur**.

---

## 🛠️ Compiler depuis les sources

### Prérequis

- **Windows 10 (1903+)** ou **Windows 11 (x64)** *(Windows 11 active le flou acrylique natif ; Windows 10 utilise des surfaces opaques)*
- **Rust** (chaîne MSVC) + **Visual Studio C++ Build Tools**
- **Node.js** et **pnpm**
- *(Optionnel, pour l'installateur)* **NSIS** (`makensis`)

### Lancer le Dock en développement

```powershell
cargo run -p muelle
```

Kirlo masque la barre des tâches Windows pendant son exécution. Appuyez sur **Ctrl+C** pour quitter proprement et la restaurer, ou restaurez-la manuellement :

```powershell
cargo run -p muelle -- --restore
```

### Lancer les Paramètres en développement

Pendant que le dock tourne, exécutez dans un second terminal :

```powershell
cd apps\settings
pnpm install
pnpm tauri dev
```

### Construire l'installateur Windows (NSIS)

```powershell
powershell -ExecutionPolicy Bypass -File .\scripts\build-installer.ps1
```

Produit `target\release\bundle\nsis\Kirlo_<version>_x64-setup.exe`.

### Vérification et tests

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --locked
pnpm --dir apps/settings test
pnpm --dir apps/settings build
```

---

## ⚙️ Configuration en direct par surface

En complément de l'application Paramètres, Kirlo écrit des fichiers JSON lisibles dans `%APPDATA%\Muelle\configs\` rechargés automatiquement à chaud :

- `dock.json` — Disposition du Dock, emplacement, couleurs de masquage et position des widgets
- `menubar.json` — Dimensions, typographie, icônes de droite et pas de volume
- `start.json` — Menu Démarrer, limites d'épinglage, catégories et menu contextuel
- `calendar.json` — Sections du Centre de notifications/calendrier, début de semaine et thème
- `control_center.json` — Disposition et vignettes du Centre de contrôle
- `alt_tab.json` / `win_tab.json` — Apparence et comportement des sélecteurs personnalisés
- `accessories.json` — Préférences du panneau de batterie d'accessoires

---

## 🗂️ Architecture du projet

| Chemin | Rôle |
| :--- | :--- |
| `apps/dock` | Binaire natif Windows (Dock, Barre de menus, Menu Démarrer, Centre de contrôle, Notifications, Sélecteurs) |
| `apps/settings` | Application Paramètres Tauri + React |
| `crates/muelle-core` | Logique de mise en page, agrandissement, liste d'apps et animations indépendante de la plateforme |
| `crates/muelle-shell` | Intégration Windows (Win32, COM, DWM, UIA, hooks, lanceur, cache d'icônes, mixeur audio) |
| `crates/muelle-config` | Schéma de configuration partagé, fichiers par surface et historique d'utilisation |
| `assets/brand` | Logos et icônes de Kirlo |
| `packaging/winget` | Modèles et manifestes WinGet pour `NoramuAIO.Kirlo` |
| `scripts` | Scripts de compilation, empaquetage NSIS et automatisation WinGet |

---

## 🔒 Confidentialité

Kirlo **ne collecte aucune télémétrie** et n'envoie aucune donnée vers des serveurs Kirlo ou Muelle. Toutes les fonctionnalités réseau sont facultatives et désactivables dans les Paramètres :

- **Utilisation des fournisseurs d'IA :** Interroge uniquement les sessions locales des outils d'IA déjà actifs. Les identifiants restent en mémoire et ne sont jamais enregistrés.
- **Météo :** Envoie des coordonnées approximatives ou une ville saisie manuellement à [Open-Meteo](https://open-meteo.com/) (recherche via [GeoNames](https://www.geonames.org/), CC BY 4.0) et utilise [BigDataCloud](https://www.bigdatacloud.com/docs/free-api/free-reverse-geocode-to-city-api) uniquement avec le consentement de localisation Windows.
- **Mises à jour :** La vérification automatique peut être désactivée dans **Paramètres → Système**.

---

## 🙏 Crédits et licence

- **Base d'origine :** Fork indépendant de **[Muelle](https://github.com/crafter-station/Muelle)** par **[crafter-station](https://github.com/crafter-station)** et tous les contributeurs de Muelle. Un grand merci à l'équipe Muelle pour l'architecture native d'origine, l'effet Génie et les bibliothèques centrales.
- **Icônes météo :** Icônes vectorielles par **[Bas Milius — Meteocons](https://github.com/basmilius/weather-icons)** (Licence MIT).
- **Licence :** Distribué sous **[Licence MIT](LICENSE)**, comme Muelle.
