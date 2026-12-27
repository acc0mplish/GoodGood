# Changelog

[한국어](ko-KR.md) · **English** · [Español](es-ES.md) · [Deutsch](de-DE.md) · [日本語](ja-JP.md) · [Français](fr-FR.md) · [Русский](ru-RU.md)

User-visible changes in each GoodGood release. Version numbers follow the 2026.11.0 format: the year, the month and the order of the release within that month. This file is translated from the [Korean changelog](ko-KR.md), entry for entry.

## [2026.12.0](https://github.com/acc0mplish/GoodGood/compare/v2026.11.0...v2026.12.0) - 2026-12-27

### Breaking changes

- **Privileged service**: The service protocol has changed. Until you update the service in Settings, rules run with the permissions of GoodGood itself. ([d06798c](https://github.com/acc0mplish/GoodGood/commit/d06798c7e9340aaaa52dae5ad6ba9bc650fbcfdb))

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

### Fixes

- **Disk details**: If the system crashes while GoodGood reads a disk, automatic reading stops from the next start. Select “Read again” to read the disk. ([1f3bb5a](https://github.com/acc0mplish/GoodGood/commit/1f3bb5a0360fc32c66899e04011e23786123c5d5))
- **Tips**: A collapsed tip box no longer comes back after a restart. ([15d3c4a](https://github.com/acc0mplish/GoodGood/commit/15d3c4a841f55c7e2ed3e9bd23310793bc0ea8e1))

### Known limitations

- **Remediation**: This version supports only the audit and evidence. It does not include the function that changes settings to fix vulnerabilities.
- **Windows Server**: The security audit and the Logs page were tested only on Windows 11. They are not yet tested on Windows Server or in a domain.
- **Docker in WSL**: Docker engines that run inside WSL are not shown.

## 2026.11.0 - 2026-11-20

### Breaking changes

- The identifier has changed to `dev.goodgood.taskmanager`, and GoodGood no longer reads the settings, history and cache of the previous version. ([95837de](https://github.com/acc0mplish/GoodGood/commit/95837de59af3b8a09dccb2cda8227b711465f275))
- The license has changed from AGPL-3.0-or-later to Apache-2.0, and the winget package identifier has changed to acc0mplish.GoodGood. ([d12709b](https://github.com/acc0mplish/GoodGood/commit/d12709bb0b226c299c853eec18d05d0769c239c2))

### Features

- The project has been renamed to GoodGood, and Korean is now the source language ([95837de](https://github.com/acc0mplish/GoodGood/commit/95837de59af3b8a09dccb2cda8227b711465f275))
- Relicensed under Apache License 2.0, and the repository address has moved to acc0mplish ([d12709b](https://github.com/acc0mplish/GoodGood/commit/d12709bb0b226c299c853eec18d05d0769c239c2))
- Scrollbars hide automatically in the Windows 11 overlay style ([baf1ffc](https://github.com/acc0mplish/GoodGood/commit/baf1ffca6c47f9cccc34638e127bf2b4ecbe5bd2))
- Release versions now follow the YYYY.MM.N scheme ([d8db761](https://github.com/acc0mplish/GoodGood/commit/d8db76133d4b638363257bb62c63decc0053bf88))

### Fixes

- The website builds even with an empty sponsor list ([f9c2c50](https://github.com/acc0mplish/GoodGood/commit/f9c2c5007fa716153c7f454901fff8a3f97a505d))
