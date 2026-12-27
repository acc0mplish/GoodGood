<div align="center">

<img src="resources/icons/logo-256.png" width="112" height="112" alt="GoodGood logo">

# GoodGood

**A fast, modern, information-rich Windows task manager**

[한국어](README.md) · **English** · [Español](README.es.md) · [Deutsch](README.de.md) · [日本語](README.ja.md) · [Français](README.fr.md) · [Русский](README.ru.md)

[![Website & Live Demo](https://img.shields.io/badge/%F0%9F%8C%90_Website_%26_Live_Demo-goodgoodtask.com-2563eb?style=for-the-badge)](https://goodgoodtask.com/en/)

Try the full interactive interface and guided tour right in your browser on the [official website](https://goodgoodtask.com/en/) — no installation required

[![Latest release](https://img.shields.io/github/v/release/acc0mplish/GoodGood?include_prereleases&sort=semver&label=release&color=2f80ed)](https://github.com/acc0mplish/GoodGood/releases)
[![Downloads](https://img.shields.io/github/downloads/acc0mplish/GoodGood/total?label=downloads&color=2ea44f)](https://github.com/acc0mplish/GoodGood/releases)
[![Platform](https://img.shields.io/badge/platform-Windows%2010%20%2F%2011%20x64-0078D4)](#-system-requirements)
[![License](https://img.shields.io/badge/license-AGPL--3.0--or--later-A42E2B?logo=gnu&logoColor=white)](LICENSE)

[Features](#-features) · [Download](#-download) · [Build from source](#-build-from-source) · [Keyboard shortcuts](#-keyboard-shortcuts) · [Documentation](#-documentation)

</div>

<br>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/screenshot-en-dark.png">
  <img src="docs/images/screenshot-en-light.png" alt="The GoodGood Processes page with apps sorted by name. Charts above the list show the last minute of CPU, memory, disk, network and GPU activity.">
</picture>

<br>

GoodGood queries Windows native APIs directly in Rust, with an interface built on GPUI Kit native components and charts that flow smoothly at the display's refresh rate. The name is “good” said twice.

## ⭐ Star history

If GoodGood is useful in your daily workflow, please consider giving it a star on GitHub. It is the most direct way to support the project and helps more people discover it.

<a href="https://www.star-history.com/#acc0mplish/GoodGood&Date">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/svg?repos=acc0mplish/GoodGood&type=Date&theme=dark">
    <img src="https://api.star-history.com/svg?repos=acc0mplish/GoodGood&type=Date" alt="Number of stars on GoodGood over time">
  </picture>
</a>

## ✨ Features

<table>
<tr>
<td width="50%" valign="top"><picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/features/audit-en-dark.svg"><img src="docs/images/features/audit-en-light.svg" width="390" alt="The Security audit page shows the compliance rate and each area; clicking the vulnerable card lists the vulnerable items with their current values"></picture><br><b>Security audit</b>: Checks the KISA Windows items (64 for servers, 18 for PCs) and shows the compliance rate, vulnerable items and how to fix them</td>
<td width="50%" valign="top"><picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/features/evidence-en-dark.svg"><img src="docs/images/features/evidence-en-light.svg" width="390" alt="In the evidence dialog, an asset ID is entered and the watermark is chosen; the server name, item number and time appear on the screen images"></picture><br><b>Evidence</b>: Saves a screen for each item and the reports in one folder, with the server name and time watermarked on the images</td>
</tr>
<tr>
<td width="50%" valign="top"><picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/features/logs-en-dark.svg"><img src="docs/images/features/logs-en-light.svg" width="390" alt="On the Logs page, clicking the failed logons card opens the events; selecting one shows the failure reason and logon type"></picture><br><b>Logs</b>: Puts failed logons, locked accounts and stopped services first, and explains error codes and failure reasons</td>
<td width="50%" valign="top"><picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/features/traffic-en-dark.svg"><img src="docs/images/features/traffic-en-light.svg" width="390" alt="Requests appear one after another in the Traffic view; selecting the 401 request shows its response body"></picture><br><b>Traffic</b>: Inspect HTTP, HTTPS and WebSocket requests and responses through a local proxy, and export them as HAR</td>
</tr>
<tr>
<td width="50%" valign="top"><picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/features/processes-en-dark.svg"><img src="docs/images/features/processes-en-light.svg" width="390" alt="The Processes page switches from the apps view to the process tree; a search for code then leaves Visual Studio Code and its child processes"></picture><br><b>Processes</b>: browse by app, process tree, or list; search, sort, and end a whole tree</td>
<td width="50%" valign="top"><picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/features/performance-en-dark.svg"><img src="docs/images/features/performance-en-light.svg" width="390" alt="The Performance page shows CPU utilization, speed, temperature, and power, with a chart for each P-core and E-core"></picture><br><b>Performance</b>: per-core CPU load, speed, temperature, and power, plus memory, disks, network, and GPU</td>
</tr>
<tr>
<td width="50%" valign="top"><picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/features/history-en-dark.svg"><img src="docs/images/features/history-en-light.svg" width="390" alt="Two moments are clicked on the 7-day charts of the History page, and the busiest processes at each are listed below"></picture><br><b>History</b>: click any moment on the 7-day charts to see the busiest processes at that time</td>
<td width="50%" valign="top"><picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/features/files-en-dark.svg"><img src="docs/images/features/files-en-light.svg" width="390" alt="A spreadsheet is dropped onto the window; a dialog lists Excel and Windows Explorer as using it, and one of them is ended"></picture><br><b>File locks</b>: drop a file or folder onto the window to list the processes using it</td>
</tr>
<tr>
<td width="50%" valign="top"><picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/features/rules-en-dark.svg"><img src="docs/images/features/rules-en-light.svg" width="390" alt="HandBrake is right-clicked, its priority is set to Low, and then Efficiency mode is turned on"></picture><br><b>Context menu</b>: set priority, turn on Efficiency mode, or add a rule that applies at every start</td>
<td width="50%" valign="top"><picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/features/ports-en-dark.svg"><img src="docs/images/features/ports-en-light.svg" width="390" alt="A search for 8080 on the Connections page finds the process listening on the port and the one connected to it, and the connection is closed"></picture><br><b>Connections and ports</b>: find connections and their processes by port, and close them</td>
</tr>
</table>

<table>
<tr>
<td width="50%" valign="top"><b>Services and startup apps</b><br>Start and stop services, change their startup type, and enable or disable startup apps</td>
<td width="50%" valign="top"><b>System tray</b><br><kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>Esc</kbd> shows or hides the window at any time; minimal resource use while hidden</td>
</tr>
<tr>
<td width="50%" valign="top"><b>Task Manager replacement</b><br>Can <a href="docs/architecture/task-manager.md">replace Windows Task Manager</a> and open on <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>Esc</kbd>; runs new tasks and restarts Windows Explorer</td>
<td width="50%" valign="top"><b>Look and languages</b><br>Mica backdrop, following the system accent color and light or dark theme; 7 interface languages</td>
</tr>
<tr>
<td width="50%" valign="top"><b>Command line and Server Core</b><br><a href="docs/guide/cli.md">Commands</a> for queries, control, security audits and reports, also on servers without a GUI</td>
<td width="50%" valign="top"><b>Permissions</b><br>Every process is visible to a standard user; the privileged service and administrator startup are optional</td>
</tr>
</table>

<sub>Owing to the space and image formats a README allows, the demos above are simplified redrawings of the GoodGood interface with sample processes and data. They are for reference only; the application itself is authoritative.</sub>

## 📦 Download

Every version, including the latest stable build and its SHA-256 checksums, is available on [GitHub Releases](https://github.com/acc0mplish/GoodGood/releases).

| File | Description |
|---|---|
| `GoodGood_<version>_x64-setup.exe` | **Installer (recommended).** Installs for all users into `Program Files`; installing and updating require administrator permission. To update, download and run the newer installer. |
| `GoodGood_<version>_x64.exe` | **Portable version.** Runs directly as a standalone executable and shares settings and history with the installed version; does not support automatic updates. |
| `SHA256SUMS.txt` | SHA-256 checksums of the release files above. |

[Code signing policy](#code-signing-policy) · [Privacy policy](PRIVACY.md#english)

## 💻 System requirements

- **Operating system**: Windows 10 version 22H2 (build 19045) or later, including Windows 11 (x64 only)
- **Graphics**: a graphics device and driver supporting DirectX 11
- **Server Core / GPU-less servers**: use `goodgood.exe --cli` instead of the GUI to inspect and control the system summary, processes, services, connections, and startup items. See [Server Core and CLI](docs/guide/cli.md).

See [compatibility](docs/guide/hardware-data.md#시스템-호환-범위) for tested Windows versions, feature differences, and permission requirements.

## 🔧 Build from source

Prerequisites:

- Rust `stable-x86_64-pc-windows-msvc` toolchain (1.100.0 or later)
- Node.js 26.x from 26.13.1 (24.x LTS from 24.22.3 is also supported) and bun 1.4.4
- Visual Studio Build Tools ("Desktop development with C++" workload)

Run the following commands in PowerShell from the repository root:

```powershell
.\start.bat           # development mode: Rust and resource changes rebuild and restart automatically; a failed build keeps the running instance
.\start.bat build     # release build: outputs target\release\goodgood.exe
```

For code checks, packaging the installer, and cleaning caches, see the [development guide](docs/development/README.md).

## 🔑 Keyboard shortcuts

| Action | Keys |
|---|---|
| Switch pages | <kbd>Ctrl</kbd>+<kbd>1</kbd> … <kbd>Ctrl</kbd>+<kbd>9</kbd> |
| Search processes | <kbd>Ctrl</kbd>+<kbd>F</kbd> |
| Temporarily pause updates | Hold <kbd>Ctrl</kbd>; release to resume (Processes and Performance) |
| Open details | <kbd>Enter</kbd> |
| End task | <kbd>Alt</kbd>+<kbd>E</kbd> or <kbd>Delete</kbd> (<kbd>Shift</kbd>+<kbd>Delete</kbd> skips the confirmation) |
| Show or hide the window (global) | <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>Esc</kbd> |

The full shortcut list is available in Settings → Keyboard shortcuts → View shortcuts, and further usage details are covered in the [user guide](docs/guide/README.md).

## 📚 Documentation

The documentation is in Korean; [online documentation](https://goodgoodtask.com/docs/) (both stable and development editions) is also available.

| Document | Overview |
|---|---|
| [User guide](docs/guide/README.md) | Interface and operations, background tray and shortcuts, settings, hardware data sources and limitations |
| [Feature guide](docs/guide/features.md) | Processes and task control, performance and hardware, history, services and startup apps, connections and ports, containers, files in use, tray and monitors, layout, permissions |
| [Development guide](docs/development/README.md) | Environment and commands, builds and caches, performance baselines and measurement |
| [Architecture](docs/architecture/README.md) | System layers and data flow, tech stack, module responsibilities |
| [Design](docs/design/README.md) | Design principles, chart animation, window appearance and materials |
| [Known issues](docs/known-issues.md) | Known limitations of the current version |
| [Changelog](changelog/en-US.md) | Detailed changes in each release |

## 🤝 Contributing

Issues and pull requests are welcome. Report security vulnerabilities privately through the security advisory page.

## 🧭 Roadmap

See the [roadmap](docs/roadmap.md) for completed milestones and the full plan. Ongoing and planned work includes:

- [ ] **Expanded hardware sensors**: continuing to broaden consumer hardware sensor coverage through the official PawnIO driver (see [hardware coverage](docs/guide/hardware-data.md))
- [ ] **Extended keyboard shortcuts**: distinguishing left and right modifiers, and supporting combinations of only modifier keys or of two non-modifier keys

<a id="code-signing-policy"></a>

## 🔐 Code signing policy

Free code signing provided by [SignPath.io](https://about.signpath.io/), certificate by [SignPath Foundation](https://signpath.org/).

Test signing is integrated; official releases currently ship without Windows Authenticode signatures. Once production signing is enabled, it will cover the GoodGood application, Task Manager helpers, uninstaller, and installer built from this repository's source by GitHub Actions. Bundled third-party programs retain their original signatures.

- **Privacy policy**: [English](PRIVACY.md#english) · [한국어](PRIVACY.md#한국어). Covers update checks enabled by default, proxy fallback, on-demand PawnIO downloads, voluntary feedback, and third-party data handling.

In-app updates use a separate Minisign release key to verify installers and version numbers; Windows Authenticode identifies the signer of an executable.

## 🙏 Acknowledgements

GoodGood is built upon the following open-source projects, with sincere thanks:

| Project | Used for |
|---|---|
| [GPUI Kit](https://gpui-kit.com/) | Native desktop components, windows, tables, and charts |
| [windows-rs](https://github.com/microsoft/windows-rs) | Rust bindings for Windows native APIs |
| [Biome](https://biomejs.dev/), [NSIS](https://nsis.sourceforge.io/) | Development checks and Windows packaging |
| [serde](https://serde.rs/), [reqwest](https://github.com/seanmonstar/reqwest) and other Rust crates | Serialization, networking, and other foundational functionality |
| [PawnIO](https://pawnio.eu/), [PawnIO.Modules](https://github.com/namazso/PawnIO.Modules) | Signed driver and collection modules behind the optional kernel sensors |
| [ZenStates-Core](https://github.com/irusanov/ZenStates-Core), [LibreHardwareMonitor](https://github.com/LibreHardwareMonitor/LibreHardwareMonitor), [GNR-SMU](https://github.com/Kyworn/gnr-smu) | CPU register layout references such as AMD SMU tables |
| [Librium](https://github.com/Daloshka/Librium) | Reference for the explicit proxy connection guidance and traffic view organization |
| [Intel IGCL](https://github.com/intel/drivers.gpu.control-library), [AMD ADL](https://github.com/GPUOpen-LibrariesAndSDKs/display-library) | GPU telemetry interfaces |

All third-party components and their license notices are listed in [THIRD-PARTY-NOTICES.txt](THIRD-PARTY-NOTICES.txt).

<!-- supporters:start · node scripts/supporters.mjs -->
<!-- supporters:end -->

## 📄 License

GoodGood is a modified version of [Argus](https://github.com/Ray-lea/Argus) (© 2026 Argus contributors). It branched from the source after version 0.5.0, has been modified separately since November 19, 2026, and is not an official Argus release.

GoodGood as a whole is free software released under the [GNU Affero General Public License](LICENSE), version 3 or any later version (`AGPL-3.0-or-later`).

<div align="center">
<br>
<sub>GoodGood · Task manager for Windows · © 2026 Argus contributors, GoodGood contributors</sub>
</div>
