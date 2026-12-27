# Änderungsprotokoll

[한국어](ko-KR.md) · [English](en-US.md) · [Español](es-ES.md) · **Deutsch** · [日本語](ja-JP.md) · [Français](fr-FR.md) · [Русский](ru-RU.md)

Für Benutzer sichtbare Änderungen der einzelnen GoodGood-Versionen. Die Versionsnummern folgen dem Format 2026.11.0: das Jahr, der Monat und die Ordnungszahl der Veröffentlichung in diesem Monat. Diese Datei ist eine Übersetzung des [koreanischen Änderungsprotokolls](ko-KR.md) und entspricht ihm Eintrag für Eintrag.

## [2026.12.0](https://github.com/acc0mplish/GoodGood/compare/v2026.11.0...v2026.12.0) - 2026-12-27

### Inkompatible Änderungen

- **Privilegierter Dienst**: Das Dienstprotokoll hat sich geändert. Bis der Dienst in den Einstellungen aktualisiert wird, laufen Regeln mit den Rechten von GoodGood selbst. ([d06798c](https://github.com/acc0mplish/GoodGood/commit/d06798c7e9340aaaa52dae5ad6ba9bc650fbcfdb))

### Neue Funktionen

- **Seite „Protokolle“**: Zeigt Windows-Ereignisprotokolle als Wichtige Ereignisse, Gruppiert und Alle Ereignisse. Filtert nach Stufe, Zeitraum, ID, Quelle und Suchtext oder nach einem Bereich in den Zeitbalken. GoodGood liest die Protokolle nur. ([1d29137](https://github.com/acc0mplish/GoodGood/commit/1d29137cd36fb7dc4836eb566763fe1695a8bd84))
- **Erklärung von Ereignissen**: Ein ausgewähltes Ereignis zeigt Meldung, Felder, XML und die Bedeutung der Fehlercodes. Konten und Adressen im Sicherheitsprotokoll bleiben verborgen, bis sie eingeblendet werden. ([7bef317](https://github.com/acc0mplish/GoodGood/commit/7bef317ad4e9c129bac6690441c67df50901e4e0))
- **Live-Ereignisse und Protokolldateien**: Zeigt neue Ereignisse live. Öffnet gespeicherte `.evtx`-Dateien, Windows-Setupprotokolle und Textprotokolle und speichert Ereignisse als CSV oder `.evtx`. ([ed9d3c4](https://github.com/acc0mplish/GoodGood/commit/ed9d3c4105090362e32d6af8f642ee958d9c4c43), [5d4bde9](https://github.com/acc0mplish/GoodGood/commit/5d4bde92914b37524bec01e69055e1cebce05986), [4676ea4](https://github.com/acc0mplish/GoodGood/commit/4676ea4b237667cd44f6ee037180dc578b252e54))
- **Zugehörige Protokolle anzeigen**: Öffnet zugehörige Ereignisse direkt aus einem Dienst, einem Prozess oder einem Punkt der Sicherheitsprüfung. ([1fe12d0](https://github.com/acc0mplish/GoodGood/commit/1fe12d02f6b92098476f37b2382db63dbcf6bfc0))
- **Seite „Sicherheitsprüfung“**: Prüft 64 Punkte für Windows-Server oder 18 Punkte für PCs nach den Kriterien von KISA 2026. Einstellungen werden nur gelesen. Sind Administratorrechte nötig, startet GoodGood neu und setzt die Prüfung fort. ([85fed03](https://github.com/acc0mplish/GoodGood/commit/85fed0353a346f44b412952b40d8ac1f5e2f4fc4), [637bdee](https://github.com/acc0mplish/GoodGood/commit/637bdee96849f083d22c15c4c3022911d9d512bd))
- **Nachweise speichern**: Speichert die Ergebnisse als Bild je Punkt, Windows-Einstellungsfenster, Zusammenfassung zugehöriger Protokolle, HTML- und CSV-Bericht und SHA-256-Liste. Bilder zeigen Computername und Uhrzeit in einer Titelleiste oder als Wasserzeichen. ([d365c81](https://github.com/acc0mplish/GoodGood/commit/d365c816d80580914cdbfaee6e19a9a8c5b21988), [a2102ce](https://github.com/acc0mplish/GoodGood/commit/a2102ce71ab9ad67a371e3daf4dc1c6b91ab13b2), [576f903](https://github.com/acc0mplish/GoodGood/commit/576f903a649fc6f74665983a0589ff027df34c09), [3e9c5ac](https://github.com/acc0mplish/GoodGood/commit/3e9c5ac2a0acd832bc1dc67d79b31b83e142a72d))
- **Ansicht „Verkehr“**: Die Seite „Verbindungen“ zeigt HTTP-, HTTPS- und WebSocket-Anfragen und -Antworten, die über den GoodGood-Proxy laufen, und exportiert sie als HAR. Die Verbindungsliste hat neue Filter und Details. ([0604501](https://github.com/acc0mplish/GoodGood/commit/06045010837245a366a17a47f397b9efc0580c5a))
- **Befehlszeile**: `goodgood.exe --cli` bietet auf Servern ohne Desktop Systemübersicht, Prozesse, Dienste, Verbindungen, Autostart-Apps und die Sicherheitsprüfung. ([0604501](https://github.com/acc0mplish/GoodGood/commit/06045010837245a366a17a47f397b9efc0580c5a))
- **Seite „Container“**: Zeigt Zustand und Auslastung von Docker-Containern schreibgeschützt. Die Seite wird in den Einstellungen aktiviert. ([66bf2ef](https://github.com/acc0mplish/GoodGood/commit/66bf2efc368f9bc844f51acc1bc24379a42127d9))
- **Prozess untersuchen**: Zeigt Threads, Handles, Module und Speicher eines Prozesses. ([6d8153c](https://github.com/acc0mplish/GoodGood/commit/6d8153ced4b578fb49eaa684454e417f2875890b))
- **Regeln je App**: Regeln legen Prozessoraffinität, Kernreservierung, Energiesparplan und Verhinderung des Energiesparmodus fest. Nach dem Beenden der App gilt wieder der ursprüngliche Energiesparplan. ([4805b5b](https://github.com/acc0mplish/GoodGood/commit/4805b5be46afbbf7e95ee88a68e1fbb10979fa2c), [b3fffe4](https://github.com/acc0mplish/GoodGood/commit/b3fffe41a5734dcf512f99e064d74f7b3e7a3889))
- **Vorschau und Ereignisse für Regeln**: Zeigt das Ergebnis einer Regel vor dem Anwenden und ein Protokoll der angewendeten Änderungen. Apps lassen sich aus installierten Programmen, Dateien oder Ordnern auswählen. ([681f50f](https://github.com/acc0mplish/GoodGood/commit/681f50f9fa61982a0b387c3306ba9aaa601a7373), [609987a](https://github.com/acc0mplish/GoodGood/commit/609987a6f3c27c6029aeea71c7324da97d15b0f6))
- **Suchbedingungen**: Filtert Prozesse, Dienste, Verbindungen und andere Listen nach Feld, Größeneinheit und Bereich. Bedingungen werden mit and, or und Klammern verknüpft. ([5ef1604](https://github.com/acc0mplish/GoodGood/commit/5ef16046ff5fdcf1eeead6d3d8b92e645fb87c6f), [3821627](https://github.com/acc0mplish/GoodGood/commit/3821627de61c511d0269a414a5210ba07c511266))
- **Kopieren**: Das Menü „Weitere Aktionen“ kopiert die sichtbare Liste als Tabelle. Zeilenmenüs kopieren Namen, Pfade, Befehlszeilen und mehr. ([a1c6d8f](https://github.com/acc0mplish/GoodGood/commit/a1c6d8f57b7e25fa453467af47c29e8e969fe77e), [c8d7b09](https://github.com/acc0mplish/GoodGood/commit/c8d7b0976be0996dfd9f992e77a0498aa36afd16))
- **Neues Symbol**: App-Symbol und Logo sind neu. Das Symbol im Infobereich verwendet standardmäßig das neue Logo, ein zuvor gewählter Stil bleibt erhalten. ([5bb5cda](https://github.com/acc0mplish/GoodGood/commit/5bb5cda81896a9d3c6250b11c831e51c645dbe1d), [78323f8](https://github.com/acc0mplish/GoodGood/commit/78323f8340f7a2a9e13691bcca4685be07960d41))
- **Seite „Einstellungen“**: Breite Fenster zeigen die Einstellungskarten in zwei Spalten. ([10da8ce](https://github.com/acc0mplish/GoodGood/commit/10da8ce5429b8bc1c3e2cd0e409a6e299746e749))

### Fehlerbehebungen

- **Datenträgerdetails**: Stürzt das System ab, während GoodGood einen Datenträger liest, stoppt das automatische Lesen ab dem nächsten Start. „Noch einmal lesen“ liest den Datenträger erneut. ([1f3bb5a](https://github.com/acc0mplish/GoodGood/commit/1f3bb5a0360fc32c66899e04011e23786123c5d5))
- **Tipps**: Ein eingeklapptes Tippfeld erscheint nach einem Neustart nicht mehr. ([15d3c4a](https://github.com/acc0mplish/GoodGood/commit/15d3c4a841f55c7e2ed3e9bd23310793bc0ea8e1))

### Bekannte Einschränkungen

- **Behebung von Schwachstellen**: Diese Version unterstützt nur Prüfung und Nachweise. Die Funktion, die Einstellungen zur Behebung ändert, ist nicht enthalten.
- **Windows Server**: Sicherheitsprüfung und Protokollseite wurden nur unter Windows 11 getestet. Tests unter Windows Server und in einer Domäne stehen noch aus.
- **Docker in WSL**: Docker-Engines, die in WSL laufen, werden nicht angezeigt.

## 2026.11.0 - 2026-11-20

### Inkompatible Änderungen

- Der Bezeichner hat sich zu `dev.goodgood.taskmanager` geändert; Einstellungen, Verlauf und Cache der vorherigen Version werden nicht mehr gelesen. ([95837de](https://github.com/acc0mplish/GoodGood/commit/95837de59af3b8a09dccb2cda8227b711465f275))
- Die Lizenz hat von AGPL-3.0-or-later zu Apache-2.0 gewechselt, und die winget-Paket-ID lautet nun acc0mplish.GoodGood. ([d12709b](https://github.com/acc0mplish/GoodGood/commit/d12709bb0b226c299c853eec18d05d0769c239c2))

### Neue Funktionen

- Das Projekt heißt nun GoodGood, und Koreanisch ist die Ausgangssprache ([95837de](https://github.com/acc0mplish/GoodGood/commit/95837de59af3b8a09dccb2cda8227b711465f275))
- Neue Lizenzierung unter der Apache License 2.0, und die Repository-Adresse ist zu acc0mplish umgezogen ([d12709b](https://github.com/acc0mplish/GoodGood/commit/d12709bb0b226c299c853eec18d05d0769c239c2))
- Bildlaufleisten werden im Overlay-Stil von Windows 11 automatisch ausgeblendet ([baf1ffc](https://github.com/acc0mplish/GoodGood/commit/baf1ffca6c47f9cccc34638e127bf2b4ecbe5bd2))
- Versionsnummern folgen nun dem Schema YYYY.MM.N ([d8db761](https://github.com/acc0mplish/GoodGood/commit/d8db76133d4b638363257bb62c63decc0053bf88))

### Fehlerbehebungen

- Die Website baut auch mit einer leeren Sponsorenliste ([f9c2c50](https://github.com/acc0mplish/GoodGood/commit/f9c2c5007fa716153c7f454901fff8a3f97a505d))
