# Changelog

[한국어](ko-KR.md) · **English** · [Español](es-ES.md) · [Deutsch](de-DE.md) · [日本語](ja-JP.md) · [Français](fr-FR.md) · [Русский](ru-RU.md)

User-visible changes in each GoodGood release. Version numbers follow the 2027.1.2-1 format: the date and the order of the release on that day. This file is translated from the [Korean changelog](ko-KR.md), entry for entry.

## [2027.1.3-1](https://github.com/acc0mplish/GoodGood/compare/v2027.1.2-6...v2027.1.3-1) - 2027-01-03

### Features

- Configure the traffic capture range and TLS decryption bypass hosts ([10ad6c0](https://github.com/acc0mplish/GoodGood/commit/10ad6c00f1d0948c4ffff8af030fad201cfc1f3e))
- **ui:** Rearrange the Connection page into 3 tabs: Connection, Traffic, and API Debug ([b18ea41](https://github.com/acc0mplish/GoodGood/commit/b18ea41b755bbef41eeaf9159f677fb885652336))
- **ui:** Add flow type filters and badges to the traffic list ([4fc6534](https://github.com/acc0mplish/GoodGood/commit/4fc6534967f1c4e56c7c382aa80c62cf52f9bc21))
- **ui:** Add SSE stream view and real-time event display to traffic details ([c745143](https://github.com/acc0mplish/GoodGood/commit/c745143705f742ce14b576dfc9c52df99d3bc528))
- Add recent connection termination history and group connection termination to the Connections page ([8ca3e0b](https://github.com/acc0mplish/GoodGood/commit/8ca3e0bce79e04ee7dcef6978e64e99d9e9d4684))
- **ui:** Edit requests and responses with traffic breakpoints to continue or pause ([35491f4](https://github.com/acc0mplish/GoodGood/commit/35491f41a04fbf2f647b2db34db3fdadf3d3bdfc))
- **ui:** Traffic timing is broken down into proxy/stream stages and reasons for termination ([ad1a204](https://github.com/acc0mplish/GoodGood/commit/ad1a20486cd1ce46267d640fec816617a9aaa1d8))
- **ui:** Add direction filters and page loading/truncation guidance to the WebSocket frame list ([2af844f](https://github.com/acc0mplish/GoodGood/commit/2af844fb018b7065577f98e0b0c4f122be451665))
- **ui:** Add instructions for checking the traffic CA trust status and for capture checks ([464b18e](https://github.com/acc0mplish/GoodGood/commit/464b18e947c511005dcdc10d07c0b31f849c7513))
- Add read and audit logs by traffic flow range for AI access ([1d100b8](https://github.com/acc0mplish/GoodGood/commit/1d100b872947dde9e8e2d7e85ac874aaebb6eb0a))
- Add a copy command and a client process indicator to the proxy connection instructions ([52935b8](https://github.com/acc0mplish/GoodGood/commit/52935b86677f38313e5233c61b246ea6d40a0e8b))
- **ui:** Add pause and archive limit settings to the traffic proxy ([5bcbdb5](https://github.com/acc0mplish/GoodGood/commit/5bcbdb5a637f5d2c4b14aefe63ff2508ccde979f))
- **ui:** Supports traffic rewriting rules and local mock responses ([fea822a](https://github.com/acc0mplish/GoodGood/commit/fea822af0f63a0665ef9a2d622e060dc029ef5bd))
- **ui:** Edit the traffic request and resubmit it, and create a new request ([3ba2a6c](https://github.com/acc0mplish/GoodGood/commit/3ba2a6c511b4cfb97de744655fa5bd18b95551c3))

### Fixes

- Fill in the new fields to initialize the merged traffic test ([6a49764](https://github.com/acc0mplish/GoodGood/commit/6a497649f8dbd8c69d694926828a3e5fb14e6d17))
- Fill in the new fields to initialize the merged AI traffic test ([2421c07](https://github.com/acc0mplish/GoodGood/commit/2421c0764d0ca3f1b3233781dfaa64cc8b65158d))
- Summarize Clippy's observations and tests of the merged traffic feature ([13b7fdf](https://github.com/acc0mplish/GoodGood/commit/13b7fdfdaa353b73028d2d7d3534bc40fec42add))
- The alternative translation path ensures that links do not lose their placeholders ([76c921e](https://github.com/acc0mplish/GoodGood/commit/76c921ea518c9d20a1a6ae9983964c2621b20c62))
- Calculate the release date based on Korean Standard Time (KST).[10101d1](https://github.com/acc0mplish/GoodGood/commit/10101d15cba2afabc52ab3cf2d6323a8a70d8a27))

## [2027.1.2-6](https://github.com/acc0mplish/GoodGood/compare/v2027.1.2-5...v2027.1.2-6) - 2027-01-02

### Features

- **ui:** Add a feature to run the selected apps with a proxy applied ([ff0fcda](https://github.com/acc0mplish/GoodGood/commit/ff0fcda84082a2eb8310724d2e32869dc3340c74))

## [2027.1.2-5](https://github.com/acc0mplish/GoodGood/compare/v2027.1.2-4...v2027.1.2-5) - 2027-01-02

### Fixes

- **ui:** Separate the programs launched by Windows Explorer to the top of the tree ([2c5d7c9](https://github.com/acc0mplish/GoodGood/commit/2c5d7c9477291165047cb4ece11087104771a965))

## [2027.1.2-4](https://github.com/acc0mplish/GoodGood/compare/v2027.1.2-3...v2027.1.2-4) - 2027-01-02

### Features

- **ui:** Groups apps and services in the process tree to show sub-totals and counts ([86769a7](https://github.com/acc0mplish/GoodGood/commit/86769a73d1d8c8e79b6ce262770369a00712ecb4))

### Fixes

- The website allows users to read the release change log, which is dated and numbered ([61cfc63](https://github.com/acc0mplish/GoodGood/commit/61cfc6324c3cc25665dd2ddf6c9657eb6f42e581)).
- Fix Rust 1.101 Clippy warnings ([9b78602](https://github.com/acc0mplish/GoodGood/commit/9b786020cb72d0d3a5ba7b6d47aa177658cb42b0))
- Ensure that audit template tests are also organized when run by administrators in the CI environment ([041d122](https://github.com/acc0mplish/GoodGood/commit/041d1220b698b339425d3ab087fa916ea727c4a4)).

## [2027.1.2-3](https://github.com/acc0mplish/GoodGood/compare/v2027.1.2-2...v2027.1.2-3) - 2027-01-02

### Fixes

- **File paths and link following**: When opening or writing history files and compression, power and SMART markers, rule events, installer targets, evidence folders and the update installer, reparse points and hard links are verified so an elevated GoodGood or installer does not overwrite another file.
- **Temporary files and output paths**: EVTX export and PDF printing choose output in a newly created directory with an unpredictable name, and installer helpers run from a directory with an administrator-only ACL.
- **Traffic proxy**: Header and chunk lines and WebSocket frames and fragmented messages have size limits and checked length arithmetic so a malicious site cannot exhaust memory or stop the proxy. Sensitive query parameter names are masked regardless of percent encoding or case, and copied curl commands quote values safely for PowerShell.
- **Browser, audit, and IPC**: PowerShell audit screens use only the system module path, imported event logs use local provider metadata only, and evidence reports open through a standard-privilege helper when elevated. The AI bridge and service verify that the responding process is the same GoodGood executable, and a squatted service pipe name is retried with a limit.
- **Other input checks**: `WINDIR` and fallback font paths, UNC paths in the installer `/D` target and in file-lock lookups are validated; dropped `HDROP` handles and formula triggers in copied list cells are checked. The website release build verifies the portable executable's signature.

## [2027.1.2-2](https://github.com/acc0mplish/GoodGood/compare/v2027.1.2-1...v2027.1.2-2) - 2027-01-02

### Features

- **Explorer file menu**: On Windows 10 and 11 client PCs only, add “Find processes using this file” to the Explorer context menu for files and folders and open the selected path in GoodGood's file-in-use dialog. Windows Server gets no menu entry, and turning the setting off or uninstalling removes only what was added for the current user. ([#136](https://github.com/acc0mplish/GoodGood/issues/136))
- **Changed settings**: The settings page's changed-from-default view lists only settings that differ from their defaults, with the current value, default value and category; open the matching setting or reset one item or all items. ([#137](https://github.com/acc0mplish/GoodGood/issues/137))
- **Audio shortcuts**: Optional global shortcuts mute every microphone at once and restore each device's previous state, or cycle the default playback and recording devices. The result appears in a notice that does not take focus. ([#138](https://github.com/acc0mplish/GoodGood/issues/138))
- **Environment variable editor**: Edit user and system environment variables and PATH with validation, automatic backups before saving and restore from backups. System variables require UAC only when saving, and new processes receive the change. ([#139](https://github.com/acc0mplish/GoodGood/issues/139))
- **Hosts editor**: Edit the hosts file while preserving comments, encoding and line endings, validate each line, and create automatic backups before saving. Writes require UAC, and external changes are reported before overwriting. ([#140](https://github.com/acc0mplish/GoodGood/issues/140))
- **Notification behavior**: The Notifications section of settings controls notification sound, holding notifications while a full-screen app is active, and how long toasts and balloons stay visible. ([#141](https://github.com/acc0mplish/GoodGood/issues/141))
- **Automatic settings backups**: Settings are backed up automatically before a profile switch, settings import or update, and the settings page lists snapshots with time, reason and version for restore. ([#142](https://github.com/acc0mplish/GoodGood/issues/142))
- **Update indicator**: While an update is available, downloading or ready, a circular dot appears on the tray icon and settings icon; skipped versions do not show a dot. ([#143](https://github.com/acc0mplish/GoodGood/issues/143))

### Fixes

- **Traffic proxy port**: When the traffic proxy's port is already in use, start it on the next free port automatically and report the actual port.
- **Process tree**: Open the tree view fully expanded by default so child processes are not hidden.
- **Traffic host health**: Show host health as an aligned table and add a button to return from a selected host to all hosts.

## [2027.1.2-1](https://github.com/acc0mplish/GoodGood/compare/v2027.1.1...v2027.1.2-1) - 2027-01-01

### Fixes

- **Version display**: Version numbers now show the date and the release sequence for that day (for example `2027.1.2-1`), and update checks and stable release detection follow the same format.

## [2027.1.1](https://github.com/acc0mplish/GoodGood/compare/v2027.1.0...v2027.1.1) - 2027-01-01

### Features

- **Security audit overview**: Place the compliance, vulnerable, reviewer check and remediable figures beside a Check history & reports card in one row. The card shows the audit standard, last check time and privilege, compliance change since the previous check, and Report save, Undo remedies and View history buttons; View history lists recent checks, remedies and saved reports. ([#123](https://github.com/acc0mplish/GoodGood/issues/123), [#124](https://github.com/acc0mplish/GoodGood/issues/124))
- **Disk capacity units**: Choose the unit for disk volumes, saved history size and folder usage from Automatic, MB, MiB, GB and GiB in Data and history settings. ([#130](https://github.com/acc0mplish/GoodGood/issues/130))
- **Security audit exceptions**: Show an Exception badge on items with an exception reason in the all items list, and remove the badge when the reason is cleared. ([#128](https://github.com/acc0mplish/GoodGood/issues/128))

### Fixes

- **Security audit remedies and output**: Separate automatic remedies from manual check items in remedy review and explain when no item is selected to apply. Remove the print button and omit the exception reason field from the HTML report when its reason is empty. ([#125](https://github.com/acc0mplish/GoodGood/issues/125), [#126](https://github.com/acc0mplish/GoodGood/issues/126), [#127](https://github.com/acc0mplish/GoodGood/issues/127))
- **XLSX report**: Write the summary, item results and remedy history sheets as text, leave out columns with no values and fill empty cells with `-` so columns stay aligned. Evidence pictures remain in the report folder and in HTML, PDF and HWPX only.
- **Settings and dialogs**: Fix the translated title and description of the force-quit shortcut in Startup and notification area, and make the alert history and system state snapshot dialogs open. ([#129](https://github.com/acc0mplish/GoodGood/issues/129), [#131](https://github.com/acc0mplish/GoodGood/issues/131), [#135](https://github.com/acc0mplish/GoodGood/issues/135))
- **Processes and traffic**: Collapse the process details thread list by default, remove its name column and limit its height with scrolling when expanded. Start the traffic proxy with the saved or default port when the field is empty after stopping it. ([#133](https://github.com/acc0mplish/GoodGood/issues/133), [#134](https://github.com/acc0mplish/GoodGood/issues/134))
- **Overview page cleanup**: Remove the Overview page from navigation and start page choices, and open a saved Overview start setting on the Processes page. ([#132](https://github.com/acc0mplish/GoodGood/issues/132))

## [2027.1.0](https://github.com/acc0mplish/GoodGood/compare/v2026.12.5...v2027.1.0) - 2027-01-01

### Features

- **Portable update**: The portable version downloads new versions automatically and installs them on exit. After updating, it starts the new version separately so it does not hand off to the existing instance, and you can turn off automatic installation on exit in Settings.
- **Process list and tree**: Select several processes and apply End task, Efficiency mode, Priority or Suspend together. Set automatic tree collapse depth and show subtree totals on collapsed parents, and use exact match, `/regex/` search and qualifier help. ([#96](https://github.com/acc0mplish/GoodGood/issues/96), [#101](https://github.com/acc0mplish/GoodGood/issues/101), [#102](https://github.com/acc0mplish/GoodGood/issues/102), [#107](https://github.com/acc0mplish/GoodGood/issues/107))
- **Process details threads**: Process details show the thread list with each thread's CPU usage, priority and state. Closing the details stops reading threads. ([#112](https://github.com/acc0mplish/GoodGood/issues/112))
- **Monitors and tray**: Attach the taskbar monitor to a secondary monitor and adjust text contrast, colors and a background strip. Choose each monitor metric's name, color, decimal places, alignment and used/total format, and add P/E/LP E core usage, per-GPU-engine usage and volume usage as metrics. Show any metric such as temperature, VRAM, disk or battery in the tray number icon, and show top processes on the desktop monitor and tray hover card. ([#98](https://github.com/acc0mplish/GoodGood/issues/98), [#104](https://github.com/acc0mplish/GoodGood/issues/104), [#106](https://github.com/acc0mplish/GoodGood/issues/106), [#109](https://github.com/acc0mplish/GoodGood/issues/109), [#110](https://github.com/acc0mplish/GoodGood/issues/110), [#114](https://github.com/acc0mplish/GoodGood/issues/114), [#115](https://github.com/acc0mplish/GoodGood/issues/115))
- **Performance, history and settings**: Choose the Overview dashboard as the start page, and add a memory usage treemap and logical processor folding by core kind and L3 cache group. Show a memory growth trend badge in the history process list, inspect service dependencies and stop dependent services together, and browse folder usage on a volume. Save and switch named profiles with Work, Gaming, Power saver and Server presets. ([#92](https://github.com/acc0mplish/GoodGood/issues/92), [#97](https://github.com/acc0mplish/GoodGood/issues/97), [#99](https://github.com/acc0mplish/GoodGood/issues/99), [#100](https://github.com/acc0mplish/GoodGood/issues/100), [#103](https://github.com/acc0mplish/GoodGood/issues/103), [#111](https://github.com/acc0mplish/GoodGood/issues/111), [#113](https://github.com/acc0mplish/GoodGood/issues/113))
- **Traffic diagnosis**: Split each traffic request into name lookup, connect, TLS, first response and body download phases to show the bottleneck, and turn failures, repeated 5xx responses, slow responses and expiring certificates into diagnosis cards with evidence and certainty. Summarize error rates and P50/P95/P99 latency per domain, and save a content-free baseline to judge changes. Add known services, sensitive data masking, user diagnosis rules, structured JSON and read-only AI access tools. ([#116](https://github.com/acc0mplish/GoodGood/issues/116), [#117](https://github.com/acc0mplish/GoodGood/issues/117), [#118](https://github.com/acc0mplish/GoodGood/issues/118), [#119](https://github.com/acc0mplish/GoodGood/issues/119), [#120](https://github.com/acc0mplish/GoodGood/issues/120), [#121](https://github.com/acc0mplish/GoodGood/issues/121), [#122](https://github.com/acc0mplish/GoodGood/issues/122))
- **Hidden alerts**: When an alert occurs while the window is hidden or minimized, show a tray balloon that opens the Performance page on click. During quiet hours, record the alert only in alert history without toasts or balloons. ([#105](https://github.com/acc0mplish/GoodGood/issues/105))

## [2026.12.5](https://github.com/acc0mplish/GoodGood/compare/v2026.12.4...v2026.12.5) - 2026-12-31

### Features

- **AI access and actions**: The AI action confirmation dialog now shows remaining time and closes when it expires, shows the current value beside the change, and puts focus on Reject with an irreversible label for process termination. AI access settings can reconnect after a connection failure and list recent queries, and GoodGood notifies you when a proposal arrives while it is hidden. ([#76](https://github.com/acc0mplish/GoodGood/issues/76), [#77](https://github.com/acc0mplish/GoodGood/issues/77), [#78](https://github.com/acc0mplish/GoodGood/issues/78), [#79](https://github.com/acc0mplish/GoodGood/issues/79), [#80](https://github.com/acc0mplish/GoodGood/issues/80), [#84](https://github.com/acc0mplish/GoodGood/issues/84))
- **Process list**: Pin processes to the top or show only pinned processes, use quick condition chips (administrator, unsigned, network use, matches a rule) to highlight or hide rows, and save named search, sort and column presets. ([#86](https://github.com/acc0mplish/GoodGood/issues/86), [#87](https://github.com/acc0mplish/GoodGood/issues/87), [#94](https://github.com/acc0mplish/GoodGood/issues/94))
- **Process inspection**: A Connections and sockets tab joins threads, handles, modules, memory and environment, showing listening and established sockets of the process. ([#88](https://github.com/acc0mplish/GoodGood/issues/88))
- **Usage thresholds, tray and alerts**: Set caution and danger thresholds for CPU, GPU, memory, disk and network in one place so table colors, alerts and graph lines share them, with a choice of emphasis strength. The tray icon can show a chosen metric. Alerts can be muted for an hour or the session and offer ending the top process, adding a rule or opening a page; CPU temperature alerts choose between average and hottest core. ([#89](https://github.com/acc0mplish/GoodGood/issues/89), [#90](https://github.com/acc0mplish/GoodGood/issues/90), [#91](https://github.com/acc0mplish/GoodGood/issues/91))
- **History and graphs**: Shift+drag on a history graph to see the minimum, average, maximum and times of the selected range and intervals above the threshold; turn graph grid lines on or off. ([#93](https://github.com/acc0mplish/GoodGood/issues/93), [#95](https://github.com/acc0mplish/GoodGood/issues/95))
- **Report saving**: Confirm the final path, contents and whether original values are included before saving, edit the subfolder name, and see per-format status and sizes, missing-font warnings and buttons to open HTML, PDF and HWPX after saving. ([#82](https://github.com/acc0mplish/GoodGood/issues/82), [#83](https://github.com/acc0mplish/GoodGood/issues/83))
- **All log channels**: Expand unread channels to see their names and reasons and move to permission settings or run as administrator. ([#81](https://github.com/acc0mplish/GoodGood/issues/81))
- **Website**: The site is served on GitHub Pages, and the home demo tour adds AI access and process action chapters, play-this-chapter-only and a note of the current coverage. ([#85](https://github.com/acc0mplish/GoodGood/issues/85))

### Fixes

- **HWPX report pictures**: Fixed pictures in HWPX reports not showing in Hancom Office by correcting the picture clip, transparency, rotation center and empty text node.
- **Security audit screen evidence**: PC-05 captures only running guide services as a one-screen list, PC-06 summarizes the installed program count and messenger candidates, PC-09 crops around the checkbox, and PC-12 now attaches an automatic logon screen.
- **Website text**: Fixed home page wait-time, curve comparison and contribution statistics showing code instead of numbers.
## [2026.12.4](https://github.com/acc0mplish/GoodGood/compare/v2026.12.3...v2026.12.4) - 2026-12-31

### Features

- **Report saving**: The save menu is now a single “Save report…” action that writes HTML, CSV, JSON, PDF, HWPX and XLSX reports to the chosen folder together with per-item evidence, attached and captured screens, before-and-after comparisons and related logs. Evidence saving from the command line uses the same formats. ([#71](https://github.com/acc0mplish/GoodGood/issues/71))
- **Log filters**: The channel and level filters on the Logs page gain All options so you can view every readable channel, every level and security audit results at once.
- **AI access**: Settings can let AI clients query GoodGood through a read-only MCP server over stdio. They can read processes, services, startup items, history and process history, hardware sensors and volume free space; the settings page shows the connection state and client setup commands. ([#72](https://github.com/acc0mplish/GoodGood/issues/72), [#73](https://github.com/acc0mplish/GoodGood/issues/73), [#74](https://github.com/acc0mplish/GoodGood/issues/74))
- **AI process actions**: When an AI client proposes an efficiency mode, priority (excluding real time), CPU affinity change or ending a single process, GoodGood shows a confirmation dialog and the `--mcp` bridge runs it only after you accept. Both permission switches in Settings are off by default, and GoodGood rechecks the PID, start time and path before running. ([#75](https://github.com/acc0mplish/GoodGood/issues/75))

### Fixes

- **Taskbar icon**: Fixed the pinned taskbar icon staying on the old icon after an update. Startup now updates pinned shortcuts to match the new executable's icon.
## [2026.12.3](https://github.com/acc0mplish/GoodGood/compare/v2026.12.2...v2026.12.3) - 2026-12-30

### Breaking changes

- **Privileged service**: The service protocol is now 14 to carry the CPU usage cap of process rules. The installer updates the service with the app; when only the portable executable is replaced, reinstall the privileged service in Settings → Privileges.

### Features

- **Command palette**: Press Ctrl+K on any page to find and run pages, running processes, services, listening ports, settings and main commands. Use the arrow keys, Enter and Esc; it does not conflict with Ctrl+F search. ([#45](https://github.com/acc0mplish/GoodGood/issues/45))
- **Process list**: Pick a window with the window picker to find its owning process. Newly started and just-exited processes are briefly highlighted, and the listening ports column and file state badges (missing from disk, temporary unsigned) are shown. ([#46](https://github.com/acc0mplish/GoodGood/issues/46), [#47](https://github.com/acc0mplish/GoodGood/issues/47), [#55](https://github.com/acc0mplish/GoodGood/issues/55), [#70](https://github.com/acc0mplish/GoodGood/issues/70))
- **Process inspection**: Opens as a docked panel under the list instead of a modal dialog so you can switch between processes. Adds an environment tab, audio playback with mute and volume controls, and SHA-256 calculation, copying and an external lookup link for the executable. ([#48](https://github.com/acc0mplish/GoodGood/issues/48), [#61](https://github.com/acc0mplish/GoodGood/issues/61), [#63](https://github.com/acc0mplish/GoodGood/issues/63), [#64](https://github.com/acc0mplish/GoodGood/issues/64))
- **Process rules**: Rules gain an optional CPU usage cap (10–95%) enforced with a Windows Job Object. ([#60](https://github.com/acc0mplish/GoodGood/issues/60))
- **History**: Drag on history curves to zoom into a range, and zoom the time axis with Ctrl+wheel or the +/− keys. The zoomed range applies consistently to moment details and CSV export. ([#50](https://github.com/acc0mplish/GoodGood/issues/50))
- **Performance**: Shows per-sensor session minimum and maximum values with reset buttons, processes using the selected GPU, and per-volume usage bars with low-space warnings on the disk view. ([#53](https://github.com/acc0mplish/GoodGood/issues/53), [#54](https://github.com/acc0mplish/GoodGood/issues/54), [#66](https://github.com/acc0mplish/GoodGood/issues/66))
- **Disks and devices**: Disk details add a SMART summary copy button and daily change history; the Devices page diagnoses old and duplicate DriverStore packages and their disk usage. ([#67](https://github.com/acc0mplish/GoodGood/issues/67), [#68](https://github.com/acc0mplish/GoodGood/issues/68))
- **Connections**: Connections can be grouped by app or process, and newly opened connections are briefly highlighted. ([#52](https://github.com/acc0mplish/GoodGood/issues/52))
- **Logs**: Open several .evtx files merged in time order, switch the displayed time zone, and save filter presets. Text logs add a split list of matching lines, line bookmarks and multiple highlighters. ([#56](https://github.com/acc0mplish/GoodGood/issues/56), [#57](https://github.com/acc0mplish/GoodGood/issues/57))
- **Traffic**: Import .har files for offline viewing, replay requests, and compare headers and bodies of two requests. ([#58](https://github.com/acc0mplish/GoodGood/issues/58))
- **Containers**: Containers are grouped by Compose project, and a read-only details panel shows ports, mounts, networks, restart policy and recent usage. ([#59](https://github.com/acc0mplish/GoodGood/issues/59))
- **Alerts and desktop**: Adds resource threshold alerts with duration conditions and alert history, a timed keep-awake timer, and automatic hiding of the desktop monitor while a full-screen app runs. The optional global shortcut that force-quits the foreground app is off by default. ([#51](https://github.com/acc0mplish/GoodGood/issues/51), [#62](https://github.com/acc0mplish/GoodGood/issues/62), [#49](https://github.com/acc0mplish/GoodGood/issues/49), [#69](https://github.com/acc0mplish/GoodGood/issues/69))
- **System state snapshot**: Compare a baseline snapshot with the current state to see added, removed and changed startup items, services, listening ports and processes, and save or load snapshots as JSON. ([#65](https://github.com/acc0mplish/GoodGood/issues/65))

### Fixes

- **Audit report**: Report saving and printing now include attached screens and captured Windows screens, and the save actions are combined into one menu. Vulnerable and manual items accept an exception reason, and the print hang and returning from a log item view are fixed.
- **Evidence images**: The watermark is reduced to three marks along the diagonal, and save dialogs now open on top of the main window and work on the second save.
- **Remedy review**: The remedy review dialog is 30% wider so the list and before/after values have more room.

## [2026.12.2](https://github.com/acc0mplish/GoodGood/compare/v2026.12.1...v2026.12.2) - 2026-12-29

### Features

- **Devices page**: Lists connected devices, driver problems, and motherboard, BIOS, CPU and memory module information by kind, and compares current and supported USB/PCIe speeds to report slow connections. You can filter and sort items, open Device Manager and copy hardware IDs. ([#35](https://github.com/acc0mplish/GoodGood/issues/35), [#36](https://github.com/acc0mplish/GoodGood/issues/36), [#37](https://github.com/acc0mplish/GoodGood/issues/37), [#38](https://github.com/acc0mplish/GoodGood/issues/38))
- **Device topology and history**: Shows controllers, hubs, ports and devices as a tree, along with empty USB ports and the disconnect history of external storage devices. Disconnect history is turned on in Settings and kept for 30 days; you can jump to the same device in the Performance and Logs pages. ([#40](https://github.com/acc0mplish/GoodGood/issues/40))
- **Device list export**: Saves the device list as CSV or HTML and prints or saves the same list on headless servers with `--cli devices`. Serial numbers, Bluetooth addresses, computer names and user-given names are omitted by default. ([#39](https://github.com/acc0mplish/GoodGood/issues/39))
- **Audit remediation**: From an audit item's menu or details, open a review window for that item alone to apply or undo the change. The remediation feature is included in shipped builds by default. Manually checked items can also be remedied after confirming a warning. ([#34](https://github.com/acc0mplish/GoodGood/issues/34), [#43](https://github.com/acc0mplish/GoodGood/issues/43))
- **Settings export and import**: Exports and imports changed settings and screen layouts as a `.json` file, also from the command line. Changes apply to the current screen right after import. ([#18](https://github.com/acc0mplish/GoodGood/issues/18))
- **Startup locations**: Shows scheduled tasks and advanced autostart locations such as RunOnce, Winlogon, AppInit_DLLs and image execution options as read-only entries. ([#20](https://github.com/acc0mplish/GoodGood/issues/20), [#32](https://github.com/acc0mplish/GoodGood/issues/32))
- **History management**: Exports system and process history for a chosen period as two CSV files, and compresses older history files in the background to reduce disk use. ([#21](https://github.com/acc0mplish/GoodGood/issues/21), [#33](https://github.com/acc0mplish/GoodGood/issues/33))
- **Process signatures and memory dumps**: Shows the digital signature status of an executable in the process table and details, and creates and saves process memory dumps. ([#19](https://github.com/acc0mplish/GoodGood/issues/19), [#22](https://github.com/acc0mplish/GoodGood/issues/22))
- **Services and network details**: Distinguishes kernel drivers on the Services page and shows subnet prefix length, default gateway and DNS servers in network details. iSCSI disks now show the correct connection type. ([#23](https://github.com/acc0mplish/GoodGood/issues/23), [#30](https://github.com/acc0mplish/GoodGood/issues/30), [#31](https://github.com/acc0mplish/GoodGood/issues/31))
- **Collection during sleep**: Stops collection during Modern Standby and resumes right after waking. It does not stop in Remote Desktop sessions. ([#17](https://github.com/acc0mplish/GoodGood/issues/17))
- **Settings and guidance text**: Arranges settings cards in two columns on wide windows and shortens long guidance text, moving details into tooltips. ([#1](https://github.com/acc0mplish/GoodGood/issues/1), [#2](https://github.com/acc0mplish/GoodGood/issues/2))

- **Audit report formats**: Saves security audit results in six formats—HTML, JSON, CSV, PDF, HWPX and XLSX—and prints them. Reports can include per-item evidence pictures and attached or captured screenshots, and use the same colors and structure as the HTML report. Choosing Pretendard or Freesentation in the Settings font option applies the same font to the screen and reports.
### Fixes

- **Screen navigation**: Adds an Overview button in the audit items view and lets the Logs page return to its main view through the view switch after opening an item. ([#41](https://github.com/acc0mplish/GoodGood/issues/41), [#42](https://github.com/acc0mplish/GoodGood/issues/42))
- **Privileged service**: Strengthened caller verification and cleanup and recovery handling in the service. ([#10](https://github.com/acc0mplish/GoodGood/issues/10))
- **Kernel sensors**: Fixed a system-wide freeze while detecting sensors on some motherboards and the wrong AMD SMU sensor table size. ([#5](https://github.com/acc0mplish/GoodGood/issues/5), [#11](https://github.com/acc0mplish/GoodGood/issues/11))
- **Unresponsive disks**: Fixed one unresponsive disk stopping all collection. ([#8](https://github.com/acc0mplish/GoodGood/issues/8))
- **Windows and shutdown**: Fixed an unresponsive state when closing with a window open, growing handles while the desktop compositor is stopped, and a hidden file dialog locking the main window. ([#7](https://github.com/acc0mplish/GoodGood/issues/7), [#24](https://github.com/acc0mplish/GoodGood/issues/24), [#25](https://github.com/acc0mplish/GoodGood/issues/25))
- **Elevated start and non-interactive sessions**: Fixed an abnormal exit in sessions without a desktop and an inability to open folders or documents when starting a new task with administrator rights. ([#6](https://github.com/acc0mplish/GoodGood/issues/6), [#15](https://github.com/acc0mplish/GoodGood/issues/15))
- **Service restart**: Restarts the service automatically after an unexpected stop and prevents the old service from reviving during update or removal. ([#16](https://github.com/acc0mplish/GoodGood/issues/16))
- **Per-process network collection for multiple users**: Fixed per-process network collection interrupting each other when several users run GoodGood as administrator. ([#14](https://github.com/acc0mplish/GoodGood/issues/14))
- **Startup program display**: Fixed entries after very long items being hidden, and large values and long command paths being truncated. ([#12](https://github.com/acc0mplish/GoodGood/issues/12))
- **Diagnostic logs and settings file privacy**: Kept account names, computer names and device serial numbers out of diagnostic log paths and settings export/import files. ([#13](https://github.com/acc0mplish/GoodGood/issues/13), [#18](https://github.com/acc0mplish/GoodGood/issues/18))
- **Hardware display**: Fixed missing temperatures on some NVMe and SATA disks and a stopped graphics card fan shown as 0 RPM. ([#27](https://github.com/acc0mplish/GoodGood/issues/27), [#28](https://github.com/acc0mplish/GoodGood/issues/28), [#29](https://github.com/acc0mplish/GoodGood/issues/29))
- **Process network status**: Shows the reason when per-process network collection fails and resumes collection when a trace session slot becomes available. ([#26](https://github.com/acc0mplish/GoodGood/issues/26))
- **Device list export**: Aligns device groups and counts between the screen, saved files and command-line output; records the read time and Bluetooth model in saved files; and does not judge memory speed on virtual machines. ([#36](https://github.com/acc0mplish/GoodGood/issues/36), [#37](https://github.com/acc0mplish/GoodGood/issues/37), [#39](https://github.com/acc0mplish/GoodGood/issues/39), [#40](https://github.com/acc0mplish/GoodGood/issues/40))
- **Settings import, startup programs and history export**: Applies imported settings to the current screen right away, keeps startup program lookups within the time limit on network paths, and swaps both history export files together. ([#18](https://github.com/acc0mplish/GoodGood/issues/18), [#20](https://github.com/acc0mplish/GoodGood/issues/20), [#32](https://github.com/acc0mplish/GoodGood/issues/32), [#33](https://github.com/acc0mplish/GoodGood/issues/33))
- **Dependency security**: Updated heapless, serde_json and url to versions that fix security advisories. ([#9](https://github.com/acc0mplish/GoodGood/issues/9))
- **Audit evidence screens**: Automatically captures the Windows screens for PC-06, PC-07, PC-09, PC-10, PC-13, PC-14 and PC-17, and centers the selected row in lists.
- **Updates**: Update checks and downloads now connect to GitHub directly, and the acceleration proxy settings are gone. When the update information cannot be found, an explanation appears instead of an HTTP error.
- **Traffic proxy port**: The port field now reads the port correctly from an address (`127.0.0.1:8080`) or old saved values, and the default port changed to 4663. Any port from 1 to 65535 can be used.

### Known limitations

- **Remediation**: Remediation only changes security settings and undoes them; it does not install Windows updates. Applying and undoing changes has not yet been tested on a real server or virtual machine. ([#34](https://github.com/acc0mplish/GoodGood/issues/34))
- **Devices page**: Real device arrival and removal notifications, disconnect history after sleep or unplugging, and speed judgments on virtual machines and varied hardware still need verification in a real environment. ([#40](https://github.com/acc0mplish/GoodGood/issues/40))
- **Windows Server**: The audit, Logs and Devices pages have been tested only on Windows 11. Windows Server and domain environments are not tested yet.
- **Docker in WSL**: Docker engines running inside WSL are not shown.

## 2026.12.1 - 2026-12-27

### Features

- **Logs page**: Shows Windows event logs as Key events, Grouped and All events. Filter by level, period, ID, source and search text, or select a range on the time bars. GoodGood only reads the logs. ([1d29137](https://github.com/acc0mplish/GoodGood/commit/1d29137cd36fb7dc4836eb566763fe1695a8bd84))
- **Event explanations**: Select an event to see its message, fields, XML and the meaning of its error codes. Accounts and addresses in the security log stay hidden until you choose to show them. ([7bef317](https://github.com/acc0mplish/GoodGood/commit/7bef317ad4e9c129bac6690441c67df50901e4e0))
- **Live events and log files**: Shows new events live. Opens saved `.evtx` files, Windows setup logs and text logs, and saves events as CSV or `.evtx`. ([ed9d3c4](https://github.com/acc0mplish/GoodGood/commit/ed9d3c4105090362e32d6af8f642ee958d9c4c43), [5d4bde9](https://github.com/acc0mplish/GoodGood/commit/5d4bde92914b37524bec01e69055e1cebce05986), [4676ea4](https://github.com/acc0mplish/GoodGood/commit/4676ea4b237667cd44f6ee037180dc578b252e54))
- **View related logs**: Opens the related events directly from a service, a process or a security audit item. ([1fe12d0](https://github.com/acc0mplish/GoodGood/commit/1fe12d02f6b92098476f37b2382db63dbcf6bfc0))
- **Security audit page**: Checks 64 Windows server items or 18 PC items from the KISA 2026 criteria. It only reads settings. When administrator rights are necessary, GoodGood restarts and continues the audit. ([85fed03](https://github.com/acc0mplish/GoodGood/commit/85fed0353a346f44b412952b40d8ac1f5e2f4fc4), [637bdee](https://github.com/acc0mplish/GoodGood/commit/637bdee96849f083d22c15c4c3022911d9d512bd))
- **Save evidence**: Saves audit results as an image for each item, Windows settings screens, a summary of related logs, HTML and CSV reports, and a SHA-256 list. Images show the computer name and time in a title bar or a watermark. ([d365c81](https://github.com/acc0mplish/GoodGood/commit/d365c816d80580914cdbfaee6e19a9a8c5b21988), [a2102ce](https://github.com/acc0mplish/GoodGood/commit/a2102ce71ab9ad67a371e3daf4dc1c6b91ab13b2), [576f903](https://github.com/acc0mplish/GoodGood/commit/576f903a649fc6f74665983a0589ff027df34c09), [3e9c5ac](https://github.com/acc0mplish/GoodGood/commit/3e9c5ac2a0acd832bc1dc67d79b31b83e142a72d))
- **Traffic view**: The Connections page shows HTTP, HTTPS and WebSocket requests and responses that pass through the GoodGood proxy, and exports them as HAR. The connection list has new filters and details. ([0604501](https://github.com/acc0mplish/GoodGood/commit/06045010837245a366a17a47f397b9efc0580c5a))
- **Command line**: Use `goodgood.exe --cli` on servers without a desktop for the system summary, processes, services, connections, startup apps and the security audit. ([0604501](https://github.com/acc0mplish/GoodGood/commit/06045010837245a366a17a47f397b9efc0580c5a))
- **Containers page**: Shows the state and usage of Docker containers, read-only. Turn on this page in Settings. ([66bf2ef](https://github.com/acc0mplish/GoodGood/commit/66bf2efc368f9bc844f51acc1bc24379a42127d9))
- **Inspect process**: Shows the threads, handles, modules and memory of a process. ([6d8153c](https://github.com/acc0mplish/GoodGood/commit/6d8153ced4b578fb49eaa684454e417f2875890b))
- **Rules for each app**: Rules can set processor affinity, core reservation, a power plan and sleep prevention. The original power plan returns when the app closes. ([4805b5b](https://github.com/acc0mplish/GoodGood/commit/4805b5be46afbbf7e95ee88a68e1fbb10979fa2c), [b3fffe4](https://github.com/acc0mplish/GoodGood/commit/b3fffe41a5734dcf512f99e064d74f7b3e7a3889))
- **Rule preview and events**: See the result of a rule before you apply it, and a record of what was applied. You can select an app from installed programs, files or folders. ([681f50f](https://github.com/acc0mplish/GoodGood/commit/681f50f9fa61982a0b387c3306ba9aaa601a7373), [609987a](https://github.com/acc0mplish/GoodGood/commit/609987a6f3c27c6029aeea71c7324da97d15b0f6))
- **Search conditions**: Filter processes, services, connections and other lists by field, size unit and range. Join conditions with and, or and parentheses. ([5ef1604](https://github.com/acc0mplish/GoodGood/commit/5ef16046ff5fdcf1eeead6d3d8b92e645fb87c6f), [3821627](https://github.com/acc0mplish/GoodGood/commit/3821627de61c511d0269a414a5210ba07c511266))
- **Copy**: Copy the visible list as a table from the More actions menu. Row menus copy names, paths, command lines and more. ([a1c6d8f](https://github.com/acc0mplish/GoodGood/commit/a1c6d8f57b7e25fa453467af47c29e8e969fe77e), [c8d7b09](https://github.com/acc0mplish/GoodGood/commit/c8d7b0976be0996dfd9f992e77a0498aa36afd16))
- **New icon**: The app icon and logo are new. The notification area icon uses the new logo by default, and a style that you selected before stays the same. ([5bb5cda](https://github.com/acc0mplish/GoodGood/commit/5bb5cda81896a9d3c6250b11c831e51c645dbe1d), [78323f8](https://github.com/acc0mplish/GoodGood/commit/78323f8340f7a2a9e13691bcca4685be07960d41))
- **Settings page**: Wide windows show the settings cards in two columns. ([10da8ce](https://github.com/acc0mplish/GoodGood/commit/10da8ce5429b8bc1c3e2cd0e409a6e299746e749))

### Known limitations

- **Remediation**: This version supports only the audit and evidence. It does not include the function that changes settings to fix vulnerabilities.
- **Windows Server**: The security audit and the Logs page were tested only on Windows 11. They are not yet tested on Windows Server or in a domain.
- **Docker in WSL**: Docker engines that run inside WSL are not shown.

### Other

- **Origin and license**: GoodGood is a modified version of [Argus](https://github.com/Ray-lea/Argus). It is released under AGPL-3.0-or-later, the same license as the original.
