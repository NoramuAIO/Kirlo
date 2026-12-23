<div align="center">

<img width="128" height="128" alt="Logo de Kirlo" src="assets/brand/kirlo-preview.png" />

# Kirlo

### Un entorno de escritorio moderno inspirado en macOS para Windows 10 y 11: Dock, Barra superior, Menú Inicio, Centro de control, Centro de notificaciones y cambiadores de ventanas

[![Plataforma](https://img.shields.io/badge/Windows-10%20%2F%2011%20(x64)-0078D6?style=flat-square&logo=windows)](https://github.com/NoramuAIO/Kirlo/releases)
[![Tecnología](https://img.shields.io/badge/Hecho%20con-Rust%20%2B%20Tauri-dea584?style=flat-square&logo=rust)](Cargo.toml)
[![Fork de Muelle](https://img.shields.io/badge/Fork%20de-crafter--station%2FMuelle-6e5494?style=flat-square&logo=github)](https://github.com/crafter-station/Muelle)
[![Licencia: MIT](https://img.shields.io/badge/Licencia-MIT-2ea44f?style=flat-square)](LICENSE)

[English](README.md) · **Español** · [Français](README.fr.md)

[Novedades de Kirlo](#-novedades-en-kirlo) · [Dock y Barra superior](#-funciones-principales-del-dock-y-la-barra-superior) · [Instalación](#-instalación) · [Compilar desde el código](#-compilar-desde-el-código-fuente) · [Configuración en vivo](#-configuración-en-vivo-por-superficie) · [Privacidad](#-privacidad) · [Créditos](#-créditos-y-licencia)

</div>

> **Aviso de fork independiente:** **Kirlo** es un fork independiente de **[Muelle](https://github.com/crafter-station/Muelle)** creado por **[crafter-station](https://github.com/crafter-station)** (Licencia MIT). Se mantiene de forma independiente con su propia hoja de ruta, identidad y lanzamientos, y no está afiliado ni respaldado por el proyecto original Muelle.
> Kirlo conserva la arquitectura nativa DirectComposition/Direct2D y la ligereza de Muelle (portando selectivamente correcciones de `v0.1.48`–`v0.1.49`), y la amplía hasta convertirla en un entorno completo para Windows con Menú Inicio propio, Centro de control, Centro de notificaciones y enfoque, Alt+Tab / Win+Tab personalizados, widgets flexibles en el Dock y un panel interactivo de uso de IA.

---

## ✨ Novedades en Kirlo

Sobre la base del dock y la barra superior de Muelle, Kirlo unifica las superficies clave del escritorio de Windows con renderizado nativo por GPU en Rust:

| Superficie | Aspectos destacados |
| :--- | :--- |
| **Menú Inicio personalizado** | Hook de teclado de bajo nivel para la tecla `Win` en un hilo dedicado de alta prioridad (estable frente a apps y juegos en pantalla completa), orden por uso frecuente, búsqueda en Ajustes de Windows, soporte completo de teclado/IME y `Ctrl+A`, tarjetas y widget de categorías, categorías personalizadas y ocultables, barra fijada desplazable con límite, desinstalación directa, títulos e iconos de juegos `.url` de Steam, vigilancia en tiempo real del Menú Inicio y migración automática de actualizaciones con ruta versionada. |
| **Centro de control y Mezclador de volumen** | Ajustes rápidos estilo vidrio esmerilado (`Win+A`, `Ctrl+Win+V`) con controles de Wi-Fi y Bluetooth según hardware, deslizadores de volumen suavizados en GPU, selector de salida de audio y **mezclador de volumen por aplicación**. |
| **Centro de notificaciones, Calendario y Enfoque** | Notificaciones emergentes personalizadas (`notificationsCustomToasts`) con botones interactivos `<action>` (por ejemplo, **Descartar** y **Posponer** en alarmas/temporizadores de Reloj vía UI Automation), supresión de banners nativos, calendario completo con vista de meses/años y temporizador de enfoque integrado. |
| **Alt+Tab y Win+Tab personalizados** | Cambiador Alt+Tab compuesto en GPU que respeta el estado maximizado sin encoger ventanas, y vista de tareas Win+Tab para cambiar de escritorio virtual y mover ventanas entre escritorios. |
| **Widgets del Dock y ubicación flexible** | Tarjeta del clima (iconos vectoriales Meteocons de Bas Milius, tarjeta animada y pronóstico de 24 horas continuas), reloj del Dock e iconos de estado (Centro de control, Sonido, Red, Bluetooth, Batería, Búsqueda, Vista de tareas, Widgets, Notificaciones) configurables en la Barra superior o en 4 posiciones del Dock (`farLeft`, `dockLeft`, `dockRight`, `farRight`). |
| **Panel de uso de IA** | Seguimiento de cuotas para **Claude Code**, **Codex**, **OpenCode Go**, **Z.ai GLM Coding Plan**, **Gemini CLI** y **Antigravity** de forma independiente en la Barra superior y/o en el Dock, en modo compacto o detallado con gráficos históricos en Direct2D. |
| **Ergonomía de escritorio** | Anclaje pegado al borde de la pantalla cuando se abren widgets con el Dock o la Barra superior ocultos, reserva opcional de área de trabajo en modo *Siempre visible* (`dockReserveSpace`), filtrado de instaladores/hosts del sistema en el Dock (`dockHideSystemHosts`), cápsula multimedia compacta en vistas previas, panel de iconos ocultos con clic izquierdo/derecho nativo y opción `runAsAdmin` para juegos con permisos de administrador. |
| **Ajustes categorizados y con búsqueda** | App de Ajustes en Tauri reorganizada con búsqueda instantánea en todas las opciones, guardado en vivo y **10 idiomas** (inglés, turco, español, francés, chino simplificado, hindi, árabe, bengalí, portugués y ruso). |

---

## 🧩 Funciones principales del Dock y la Barra superior

Heredadas y perfeccionadas a partir de **[Muelle](https://github.com/crafter-station/Muelle)**:

- **Dock estilo vidrio** con ampliación fluida bajo el cursor y colocación **abajo, a la izquierda o a la derecha**.
- **Gestión de aplicaciones**: abrir, fijar, reordenar, agrupar apps fijadas en carpetas, arrastrar y soltar archivos sobre apps, Descargas o Papelera, y listas de accesos directos (Jump Lists) nativas con clic derecho.
- **Vistas previas en vivo y efecto Genio**: pasa el cursor sobre apps con varias ventanas para previsualizarlas y cambiar entre ellas; minimiza ventanas con la animación Genio o mantenlas como miniaturas en vivo.
- **Modos de visibilidad**: **Siempre visible** (con reserva opcional de margen para ventanas maximizadas), **Automático** (ocultación suave con velocidad configurable) o **Inteligente** (se oculta solo cuando una ventana activa llega debajo).
- **Apariencia y fondos de pantalla**: sigue a Windows o elige Claro, Oscuro, Cristal esmerilado, Transparente o Liquid Glass, además de colores/opacidad al ocultarse y galería de fondos con rotación automática.
- **Barra superior**: nombre de la app activa, reloj, red (Ethernet abre `ms-settings:network-ethernet`), control de volumen y música con la rueda del ratón, monitor del sistema (CPU, memoria y red), indicadores de micrófono/cámara, iconos ocultos, batería de accesorios inalámbricos compatibles y soporte multimonitor.
- **Mascotas pixel-art animadas**: Santa, el cangrejo de Claude, gato, zorro, capibara, mochi y chica que reaccionan a eventos del sistema, uso de IA, batería y descansos opcionales.
- **Lanzamiento fiable e iconos siempre actualizados**: respeta la carpeta de inicio (`WorkingDirectory`), argumentos y mayúsculas/minúsculas de disco en accesos `.lnk` (corrigiendo OBS Studio, Epic Games Launcher, etc.), con caché de iconos `WDI5` que detecta cambios de tamaño, fecha, accesos directos y paquetes MSIX.

> El efecto Genio está **activado por defecto** y puede desactivarse en **Ajustes → Ventanas**. Mientras está activo, Kirlo desactiva temporalmente las transiciones nativas de minimizado y las restaura al cerrar.

---

## 📦 Instalación

### Instalador directo (recomendado)

1. Descarga el último **`Kirlo_1.0.0_x64-setup.exe`** (o **`Kirlo-Setup.exe`**) desde [Releases](https://github.com/NoramuAIO/Kirlo/releases) (o compílalo con `.\scripts\build-installer.ps1`).
2. Ejecútalo en **Windows 10 (versión 1903 o posterior)** o **Windows 11 (64 bits)**. Se instala por usuario sin requerir permisos de administrador.
3. Al ser una compilación comunitaria sin firma comercial, Windows SmartScreen puede mostrar un aviso: elige **Más información → Ejecutar de todas formas**.
4. Abre **Kirlo** desde el Menú Inicio y haz clic derecho en el Dock o la Barra superior para abrir **Ajustes**.

### Manifiestos de WinGet

Los manifiestos validados de WinGet para `NoramuAIO.Kirlo` están incluidos en `packaging/winget/manifests/n/NoramuAIO/Kirlo/`:

```powershell
# Instalar desde la carpeta local de manifiestos (requiere habilitar manifiestos locales en winget)
winget install --manifest packaging/winget/manifests/n/NoramuAIO/Kirlo/1.0.0
```

Una vez enviado e indexado en `microsoft/winget-pkgs`, también podrá instalarse con:

```powershell
winget install NoramuAIO.Kirlo
```

> **Consejo para juegos en pantalla completa como administrador:** Si juegas títulos con permisos elevados (como sistemas anti-cheat) y quieres que la tecla `Win` abra siempre el Menú Inicio de Kirlo, activa **Ajustes → Sistema → Ejecutar como administrador**.

---

## 🛠️ Compilar desde el código fuente

### Requisitos previos

- **Windows 10 (1903+)** o **Windows 11 (x64)** *(Windows 11 habilita el desenfoque acrílico nativo; Windows 10 usa superficies sólidas)*
- **Rust** (toolchain MSVC) + **Visual Studio C++ Build Tools**
- **Node.js** y **pnpm**
- *(Opcional, para generar el instalador)* **NSIS** (`makensis`)

### Ejecutar el Dock en desarrollo

```powershell
cargo run -p muelle
```

Kirlo oculta la barra de tareas de Windows mientras se ejecuta. Pulsa **Ctrl+C** para salir y restaurarla automáticamente, o restáurala de forma manual con:

```powershell
cargo run -p muelle -- --restore
```

### Ejecutar Ajustes en desarrollo

Con el dock abierto, ejecuta en otra terminal:

```powershell
cd apps\settings
pnpm install
pnpm tauri dev
```

### Generar el instalador de Windows (NSIS)

```powershell
powershell -ExecutionPolicy Bypass -File .\scripts\build-installer.ps1
```

Genera `target\release\bundle\nsis\Kirlo_<versión>_x64-setup.exe`.

### Verificación y pruebas

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --locked
pnpm --dir apps/settings test
pnpm --dir apps/settings build
```

---

## ⚙️ Configuración en vivo por superficie

Además de la interfaz gráfica de Ajustes, Kirlo guarda archivos JSON editables en `%APPDATA%\Muelle\configs\` que se recargan en vivo:

- `dock.json` — Diseño del Dock, ubicación, colores al ocultarse y posición de widgets
- `menubar.json` — Dimensiones, tipografía, iconos del lado derecho y paso de volumen
- `start.json` — Menú Inicio, límites de fijados, categorías y menú contextual
- `calendar.json` — Secciones del Centro de notificaciones y calendario, inicio de semana y tema
- `control_center.json` — Diseño y mosaicos del Centro de control
- `alt_tab.json` / `win_tab.json` — Aspecto y comportamiento de los cambiadores personalizados
- `accessories.json` — Preferencias del panel de batería de accesorios

---

## 🗂️ Estructura del proyecto

| Ruta | Propósito |
| :--- | :--- |
| `apps/dock` | Binario nativo de Windows (Dock, Barra superior, Menú Inicio, Centro de control, Notificaciones, Cambiadores) |
| `apps/settings` | Aplicación de Ajustes en Tauri + React |
| `crates/muelle-core` | Lógica de diseño, ampliación, lista de apps y animaciones independiente de la plataforma |
| `crates/muelle-shell` | Integración con Windows (Win32, COM, DWM, UIA, hooks, lanzador, caché de iconos, mezclador de audio) |
| `crates/muelle-config` | Esquema de configuración compartida, archivos por superficie e historial de uso |
| `assets/brand` | Logotipos e iconos de Kirlo |
| `packaging/winget` | Plantillas y manifiestos de WinGet para `NoramuAIO.Kirlo` |
| `scripts` | Scripts de compilación, empaquetado NSIS y automatización de WinGet |

---

## 🔒 Privacidad

Kirlo **no recopila telemetría** ni envía datos a servidores de Kirlo o Muelle. Todas las funciones de red son opcionales y pueden desactivarse en Ajustes:

- **Uso de proveedores de IA:** Consulta únicamente las sesiones locales de las herramientas de IA que ya utilizas. Las credenciales permanecen en memoria y nunca se almacenan.
- **Clima:** Envía coordenadas aproximadas o una ciudad buscada manualmente a [Open-Meteo](https://open-meteo.com/) (búsqueda con [GeoNames](https://www.geonames.org/), CC BY 4.0) y usa [BigDataCloud](https://www.bigdatacloud.com/docs/free-api/free-reverse-geocode-to-city-api) solo con permiso de ubicación de Windows para resolver el nombre de la ciudad.
- **Actualizaciones:** La comprobación automática puede desactivarse en **Ajustes → Sistema**.

---

## 🙏 Créditos y licencia

- **Base original:** Fork independiente de **[Muelle](https://github.com/crafter-station/Muelle)** por **[crafter-station](https://github.com/crafter-station)** y todos sus colaboradores. Muchas gracias al equipo de Muelle por construir la arquitectura nativa original del dock, el efecto Genio y las bibliotecas base.
- **Iconos del clima:** Iconos vectoriales por **[Bas Milius — Meteocons](https://github.com/basmilius/weather-icons)** (Licencia MIT).
- **Licencia:** Distribuido bajo la **[Licencia MIT](LICENSE)**, al igual que Muelle.
