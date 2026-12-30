# Oniri Studio

Estudio nativo en **Rust** (`egui` + `wgpu`) para ilustración y animación 2D tradicional e híbrida.

## Características principales

- **Animación tradicional frame a frame**: hoja de exposición, papel cebolla configurable, mesa de luz, rangos de reproducción/exportación, claves de movimiento y editor de gráficas de 6 canales.
- **Animación vectorial híbrida y herramientas vectoriales**: pinceles normales y vectoriales, curvas Bézier cúbicas rasterizadas con el motor real de pinceles, edición de puntos de control, borrador vectorial hasta la intersección, pellizco, simplificación, conexión e interpolación vectorial (Point / Shape Tween).
- **Huesos 2D y cinemática**: armaduras con FK, IK analítico de 2 huesos, CCD y skinning LBS para trazos vectoriales o capas vinculadas.
- **Cámara 2D y composición GPU**: emparentado de capas, previsualización de cámara y caché de reproducción LZ4.
- **Asistente de sombreado (Shading Assist)**: generación de sombras (`Cel` / `Smooth`) y separación de líneas de sombra respecto al color base.
- **Multi-documento y portapapeles de cels entre archivos**: pestañas, vista dividida y ventanas independientes con copia/pegado de grupos de cels (con sus pistas, vectores, claves de movimiento y metadatos) separado de la copia/pegado de dibujo.
- **Lápiz y tableta**: soporte dual en Windows (**Windows Ink** y **Wintab `wintab32.dll`** en vivo con diagnóstico) y protocolo nativo `zwp_tablet_v2` en Linux/Wayland.
- **Diagnóstico y reporte de errores**: telemetría estrictamente local (sin envíos automáticos), registro de fallos con contexto reciente y ventana de reporte (GitHub Issues, Markdown y exportación JSON).
- **Formatos y flujo de trabajo**: archivos nativos `.oniri`, importación de `.clip`, pantalla de inicio con plantillas y proyectos recientes, y puente MCP opcional para asistentes de IA (ver [README_MCP.md](README_MCP.md)).

---

## Instalación en Windows

### Opción 1: Descargar una versión compilada (recomendado)

Visita [GitHub Releases](https://github.com/DavidAgr5421/Oniri/releases) y descarga una de las siguientes opciones para Windows x64:

- **Instalador (`Oniri-Setup-<versión>.exe`)**
  1. Ejecuta el instalador y sigue el asistente.
  2. Registra la extensión `.oniri`, crea accesos directos en el menú Inicio/Escritorio e incluye desinstalador.
- **Versión portátil (`Oniri-<versión>-windows-x64-portable.zip`)**
  1. Extrae el archivo ZIP en una carpeta de tu preferencia.
  2. Ejecuta `Oniri.exe`.

#### Verificar integridad (opcional)

Puedes comprobar el hash SHA-256 de la descarga contra el archivo `SHA256SUMS.txt` de la release desde PowerShell:

```powershell
Get-FileHash .\Oniri-Setup-<versión>.exe -Algorithm SHA256
Get-Content .\SHA256SUMS.txt
```

#### Actualizaciones automáticas

Desde la aplicación puedes comprobar nuevas versiones en **Ayuda › Buscar actualizaciones…** y elegir el canal en **Edición › Opciones de actualización…** (disponible en Windows y Linux):

- **Estable (solo lanzamientos)**: el comprobador normal solo busca lanzamientos oficiales (GitHub Releases).
- **Dev (por commits)**: actualiza usando los últimos commits de `master` mediante la pre-release continua `dev`. **Aviso:** son versiones inestables y con posibles errores.

### Opción 2: Compilar desde el código fuente

#### Requisitos

- [Rust](https://rustup.rs/) (toolchain estable).
- **Visual Studio 2022 Build Tools** con la carga de trabajo **Desarrollo para el escritorio con C++** (MSVC v143 + Windows SDK).
- *(Opcional)* [Inno Setup 6](https://jrsoftware.org/isinfo.php) si deseas generar el instalador `.exe`.

#### Pasos

```powershell
git clone https://github.com/DavidAgr5421/Oniri.git
cd Oniri
cargo build --release -p oniri-desktop
.\target\release\oniri-desktop.exe
```

Para generar el paquete portátil ZIP (y el instalador si Inno Setup 6 está instalado):

```powershell
.\scripts\build-release.ps1
```

Los artefactos se generan en `release-artifacts/` (junto con `SHA256SUMS.txt`).

---

## Instalación en Linux

### Opción 1: Descargar una versión compilada (recomendado)

Visita [GitHub Releases](https://github.com/DavidAgr5421/Oniri/releases) y descarga `Oniri-<versión>-linux-x64.tar.gz` (compilado en Ubuntu 22.04 para compatibilidad con `glibc >= 2.35` en Ubuntu, Debian 12+, Linux Mint, Fedora, Arch y derivadas):

```bash
tar -xzf Oniri-<versión>-linux-x64.tar.gz
cd Oniri-<versión>-linux-x64
./install.sh     # instala en ~/.local/bin/oniri, registra el menú y archivos .oniri
```

También puedes ejecutar `./oniri` directamente sin instalar. Para desinstalar: `./uninstall.sh`.

#### Dependencias de ejecución

Oniri usa **Vulkan** por defecto en Linux (con soporte opcional para OpenGL vía `--gpu gl`). Asegúrate de tener instalado el controlador Vulkan de tu GPU (por ejemplo `mesa-vulkan-drivers` en Debian/Ubuntu/Fedora o `vulkan-intel` / `vulkan-radeon` en Arch).

### Opción 2: Compilar desde el código fuente

#### Requisitos del sistema

1. Instala [Rust](https://rustup.rs/):

   ```bash
   curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
   ```

2. Instala las dependencias nativas necesarias para `eframe`, `wgpu`, `rfd` (diálogos nativos) y `arboard` (portapapeles):

   - **Debian / Ubuntu / Mint:**

     ```bash
     sudo apt update
     sudo apt install -y \
       build-essential pkg-config \
       libgtk-3-dev libglib2.0-dev \
       libx11-dev libxcb1-dev libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev \
       libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev \
       libvulkan-dev mesa-vulkan-drivers
     ```

   - **Fedora:**

     ```bash
     sudo dnf install -y \
       gcc gcc-c++ make pkgconfig \
       gtk3-devel glib2-devel \
       libX11-devel libxcb-devel libxkbcommon-devel libxkbcommon-x11-devel wayland-devel \
       vulkan-loader-devel mesa-vulkan-drivers
     ```

   - **Arch Linux / Manjaro:**

     ```bash
     sudo pacman -S --needed \
       base-devel pkgconf \
       gtk3 glib2 \
       libx11 libxcb libxkbcommon libxkbcommon-x11 wayland \
       vulkan-icd-loader vulkan-headers
     ```

#### Compilar e instalar

```bash
git clone https://github.com/DavidAgr5421/Oniri.git
cd Oniri
cargo build --release -p oniri-desktop
./packaging/linux/install.sh
```

Para generar el paquete portátil `.tar.gz` en `release-artifacts/` (junto con `SHA256SUMS.txt`):

```bash
./scripts/build-release-linux.sh
```

### Notas de compatibilidad en Linux

El núcleo del estudio (lienzo GPU con Vulkan por defecto, pinceles, vectores, huesos, línea de tiempo, `.oniri`, apertura de archivos por CLI/asociación MIME, importación `.clip` y comprobador/instalador de actualizaciones vía `curl`/`wget` + `install.sh`) es multiplataforma. En Wayland se incluye soporte nativo de tableta vía `zwp_tablet_v2` (presión, inclinación, rotación, borrador, hover y botones laterales). Algunas integraciones específicas siguen implementadas solo para Windows:

- Presión/inclinación de tableta vía Windows Ink / WinTab.
- Puente MCP por named pipe (`\\.\pipe\oniri-mcp`).

---

## Desarrollo y pruebas

Para ejecutar toda la suite de pruebas del workspace:

```bash
cargo test --workspace
```

Para configurar la integración opcional con agentes de IA mediante MCP (Windows), consulta [README_MCP.md](README_MCP.md).
