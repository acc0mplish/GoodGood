# Änderungsprotokoll

[한국어](ko-KR.md) · [English](en-US.md) · [Español](es-ES.md) · **Deutsch** · [日本語](ja-JP.md) · [Français](fr-FR.md) · [Русский](ru-RU.md)

Für Benutzer sichtbare Änderungen der einzelnen GoodGood-Versionen. Die Versionsnummern folgen dem Format 2027.1.2-1: das Datum und die Ordnungszahl der Veröffentlichung an diesem Tag. Diese Datei ist eine Übersetzung des [koreanischen Änderungsprotokolls](ko-KR.md) und entspricht ihm Eintrag für Eintrag.

## [2027.1.3-1](https://github.com/acc0mplish/GoodGood/compare/v2027.1.2-6...v2027.1.3-1) - 2027-01-03

### Neue Funktionen

- Konfigurieren Sie den Bereich der Traffic-Erfassung und die Bypass-Hosts für die TLS-Entschlüsselung ([10ad6c0](https://github.com/acc0mplish/GoodGood/commit/10ad6c00f1d0948c4ffff8af030fad201cfc1f3e))
- **ui:** Die Verbindungsseite wird in 3 Registerkarten neu angeordnet: Verbindung, Datenverkehr und API-Debugging ([b18ea41](https://github.com/acc0mplish/GoodGood/commit/b18ea41b755bbef41eeaf9159f677fb885652336))
- **ui:** Hinzufügen eines Filters für die Art des Datenverkehrs und eines Badges zur Liste des Datenverkehrs ([4fc6534](https://github.com/acc0mplish/GoodGood/commit/4fc6534967f1c4e56c7c382aa80c62cf52f9bc21))
- **ui:** Hinzufügen der SSE-Stream-Ansicht und der Anzeige von Echtzeit-Ereignissen zu den Traffic-Details ([c745143](https://github.com/acc0mplish/GoodGood/commit/c745143705f742ce14b576dfc9c52df99d3bc528))
- Auf der Verbindungsseite werden der zuletzt beendete Verbindungsverlauf und die Beendigung der Gruppenverbindung hinzugefügt ([8ca3e0b](https://github.com/acc0mplish/GoodGood/commit/8ca3e0bce79e04ee7dcef6978e64e99d9e9d4684))
- **ui:** Bearbeiten Sie Anfragen und Antworten mit Traffic-Breakpoints und fahren Sie fort oder unterbrechen Sie ([35491f4](https://github.com/acc0mplish/GoodGood/commit/35491f41a04fbf2f647b2db34db3fdadf3d3bdfc))
- **ui:** Die Traffic-Zeiten werden in Proxy-/Stream-Phasen und Beendigungsgründe unterteilt ([ad1a204](https://github.com/acc0mplish/GoodGood/commit/ad1a20486cd1ce46267d640fec816617a9aaa1d8))
- **ui:** Hinzufügen eines Richtungsfilters sowie von Hinweisen zum Laden und Abschneiden von Seiten zur Liste der WebSocket-Frames ([2af844f](https://github.com/acc0mplish/GoodGood/commit/2af844fb018b7065577f98e0b0c4f122be451665))
- **ui:** Es werden Hinweise zur Überprüfung des Vertrauensstatus der Traffic-CA und zur Überprüfung der Erfassung hinzugefügt ([464b18e](https://github.com/acc0mplish/GoodGood/commit/464b18e947c511005dcdc10d07c0b31f849c7513))
- Hinzufügen von Lese- und Prüfprotokollen nach Traffic-Flow-Bereichen für den AI-Zugriff ([1d100b8](https://github.com/acc0mplish/GoodGood/commit/1d100b872947dde9e8e2d7e85ac874aaebb6eb0a))
- Dem Hinweis zur Proxy-Verbindung werden ein Befehl zum Kopieren und eine Anzeige des Client-Prozesses hinzugefügt ([52935b8](https://github.com/acc0mplish/GoodGood/commit/52935b86677f38313e5233c61b246ea6d40a0e8b))
- **ui:** Dem Traffic-Proxy werden eine Pausierungsfunktion und ein Limit für die Archivierung hinzugefügt ([5bcbdb5](https://github.com/acc0mplish/GoodGood/commit/5bcbdb5a637f5d2c4b14aefe63ff2508ccde979f))
- **ui:** Unterstützt Regeln zum Umschreiben von Datenverkehr und lokale Mock-Antworten ([fea822a](https://github.com/acc0mplish/GoodGood/commit/fea822af0f63a0665ef9a2d622e060dc029ef5bd))
- **ui:** Bearbeiten und erneutes Senden der Verkehrsanfrage und Erstellen einer neuen Anfrage ([3ba2a6c](https://github.com/acc0mplish/GoodGood/commit/3ba2a6c511b4cfb97de744655fa5bd18b95551c3))

### Fehlerbehebungen

- Füllen Sie die neuen Felder für die Initialisierung des Tests des zusammengeführten Datenverkehrs aus ([6a49764](https://github.com/acc0mplish/GoodGood/commit/6a497649f8dbd8c69d694926828a3e5fb14e6d17))
- Füllen Sie die neuen Felder für die Initialisierung des Tests des zusammengeführten KI-Verkehrs aus ([2421c07](https://github.com/acc0mplish/GoodGood/commit/2421c0764d0ca3f1b3233781dfaa64cc8b65158d))
- Zusammenfassung der Clippy-Hinweise und -Tests für die zusammengeführte Traffic-Funktion ([13b7fdf](https://github.com/acc0mplish/GoodGood/commit/13b7fdfdaa353b73028d2d7d3534bc40fec42add))
- Der alternative Übersetzungspfad sorgt dafür, dass die Link-Platzhalter nicht verloren gehen ([76c921e](https://github.com/acc0mplish/GoodGood/commit/76c921ea518c9d20a1a6ae9983964c2621b20c62))
- Das Veröffentlichungsdatum wird nach koreanischer Zeit berechnet ([10101d1](https://github.com/acc0mplish/GoodGood/commit/10101d15cba2afabc52ab3cf2d6323a8a70d8a27))

## [2027.1.2-6](https://github.com/acc0mplish/GoodGood/compare/v2027.1.2-5...v2027.1.2-6) - 2027-01-02

### Neue Funktionen

- **ui:** Es wird die Funktion hinzugefügt, nur für ausgewählte Apps einen Proxy anzuwenden und sie auszuführen ([ff0fcda](https://github.com/acc0mplish/GoodGood/commit/ff0fcda84082a2eb8310724d2e32869dc3340c74))

## [2027.1.2-5](https://github.com/acc0mplish/GoodGood/compare/v2027.1.2-4...v2027.1.2-5) - 2027-01-02

### Fehlerbehebungen

- **ui:** Vom Windows-Explorer gestartete Programme werden an die oberste Ebene des Baums verschoben ([2c5d7c9](https://github.com/acc0mplish/GoodGood/commit/2c5d7c9477291165047cb4ece11087104771a965))

## [2027.1.2-4](https://github.com/acc0mplish/GoodGood/compare/v2027.1.2-3...v2027.1.2-4) - 2027-01-02

### Neue Funktionen

- **ui:** Gruppiert Apps und Dienste im Prozessbaum und zeigt Zwischensummen und Anzahl an ([86769a7](https://github.com/acc0mplish/GoodGood/commit/86769a73d1d8c8e79b6ce262770369a00712ecb4))

### Fehlerbehebungen

- Die Website ermöglicht das Lesen des Änderungsprotokolls der Releases mit Datum und fortlaufender Nummer ([61cfc63](https://github.com/acc0mplish/GoodGood/commit/61cfc6324c3cc25665dd2ddf6c9657eb6f42e581)).
- Behebung der von Clippy beanstandeten Fehler in Rust 1.101 ([9b78602](https://github.com/acc0mplish/GoodGood/commit/9b786020cb72d0d3a5ba7b6d47aa177658cb42b0))
- Der Audit-Template-Test sollte auch bei der Ausführung durch den Administrator in der CI-Umgebung bereinigt werden ([041d122](https://github.com/acc0mplish/GoodGood/commit/041d1220b698b339425d3ab087fa916ea727c4a4)).

## [2027.1.2-3](https://github.com/acc0mplish/GoodGood/compare/v2027.1.2-2...v2027.1.2-3) - 2027-01-02

### Fehlerbehebungen

- **Dateipfade und Linkverfolgung**: Beim Öffnen oder Schreiben von Verlaufsdateien und ihrer Kompression, Energie- und SMART-Markierungen, Regelereignissen, Installationszielen, Nachweisordnern und dem Update-Installer werden Reparse-Punkte und harte Links geprüft, damit ein erhöhtes GoodGood oder der Installer keine andere Datei überschreibt.
- **Temporäre Dateien und Ausgabepfade**: EVTX-Export und PDF-Druck wählen die Ausgabe in einem neu angelegten Verzeichnis mit unvorhersehbarem Namen, und Installer-Hilfsprogramme laufen aus einem Verzeichnis mit reiner Administrator-ACL.
- **Traffic-Proxy**: Kopf- und Blockzeilen sowie WebSocket-Frames und fragmentierte Nachrichten haben Größenlimits und geprüfte Längenberechnungen, damit eine bösartige Website nicht den Speicher erschöpft oder den Proxy anhält. Sensible Abfrageparameternamen werden unabhängig von Prozentkodierung oder Groß- und Kleinschreibung maskiert, und kopierte curl-Befehle zitieren Werte sicher für PowerShell.
- **Browser, Audit und IPC**: PowerShell-Auditbildschirme verwenden nur den Systemmodulpfad, importierte Ereignisprotokolle nur lokale Anbietermetadaten, und Nachweisberichte werden bei erhöhtem GoodGood über ein Hilfsprogramm mit Standardrechten geöffnet. KI-Brücke und Dienst prüfen, dass der antwortende Prozess dieselbe GoodGood-Executable ist, und ein belegter Dienst-Pipe-Name wird begrenzt erneut versucht.
- **Weitere Eingabeprüfungen**: `WINDIR` und Fallback-Schriftpfade, UNC-Pfade im `/D`-Ziel des Installers und bei der Dateisperrensuche werden geprüft; abgelegte `HDROP`-Handles und Formelauslöser in kopierten Listenzellen werden kontrolliert. Der Website-Release-Build prüft die Signatur der portablen Executable.

## [2027.1.2-2](https://github.com/acc0mplish/GoodGood/compare/v2027.1.2-1...v2027.1.2-2) - 2027-01-02

### Neue Funktionen

- **Explorer-Dateimenü**: Nur auf Client-PCs mit Windows 10 und 11 fügt das Kontextmenü des Explorers für Dateien und Ordner „Prozesse suchen, die diese Datei verwenden“ hinzu und öffnet den gewählten Pfad im Dateisperren-Dialog von GoodGood. Windows Server erhält keinen Menüeintrag; beim Ausschalten der Einstellung oder beim Entfernen wird nur das für den aktuellen Benutzer Hinzugefügte gelöscht. ([#136](https://github.com/acc0mplish/GoodGood/issues/136))
- **Geänderte Einstellungen**: Die Ansicht „Vom Standard abweichende Einstellungen“ zeigt nur Einstellungen mit aktuellem Wert, Standardwert und Kategorie; ein Klick öffnet die Einstellung, und einzelne oder alle Einträge lassen sich zurücksetzen. ([#137](https://github.com/acc0mplish/GoodGood/issues/137))
- **Audio-Tastenkürzel**: Optionale globale Tastenkürzel schalten alle Mikrofone gleichzeitig stumm und stellen den vorherigen Zustand jedes Geräts wieder her oder wechseln das Standard-Wiedergabe- und -Aufnahmegerät. Das Ergebnis erscheint in einem Hinweis, der den Fokus nicht stiehlt. ([#138](https://github.com/acc0mplish/GoodGood/issues/138))
- **Umgebungsvariablen-Editor**: Bearbeitet Benutzer- und System-Umgebungsvariablen sowie PATH mit Prüfung, automatischer Sicherung vor dem Speichern und Wiederherstellung aus Sicherungen. Systemvariablen verlangen UAC nur beim Speichern; neue Prozesse erhalten die Änderung. ([#139](https://github.com/acc0mplish/GoodGood/issues/139))
- **Hosts-Editor**: Bearbeitet die hosts-Datei unter Beibehaltung von Kommentaren, Kodierung und Zeilenenden, prüft jede Zeile und legt vor dem Speichern automatische Sicherungen an. Schreiben verlangt UAC und meldet externe Änderungen vor dem Überschreiben. ([#140](https://github.com/acc0mplish/GoodGood/issues/140))
- **Benachrichtigungsverhalten**: Der Abschnitt Benachrichtigungen steuert Benachrichtigungstöne, das Zurückhalten während einer Vollbild-App und die Anzeigedauer von Hinweisen. ([#141](https://github.com/acc0mplish/GoodGood/issues/141))
- **Automatische Einstellungssicherungen**: Einstellungen werden vor Profilwechsel, Import oder Update automatisch gesichert; die Einstellungsseite listet Sicherungen mit Zeit, Grund und Version zur Wiederherstellung. ([#142](https://github.com/acc0mplish/GoodGood/issues/142))
- **Update-Anzeige**: Solange ein Update verfügbar ist, heruntergeladen wird oder bereitsteht, erscheint ein runder Punkt am Taskleisten- und Einstellungssymbol; übersprungene Versionen zeigen keinen Punkt. ([#143](https://github.com/acc0mplish/GoodGood/issues/143))

### Fehlerbehebungen

- **Port des Traffic-Proxys**: Ist der Port des Traffic-Proxys bereits belegt, startet er automatisch auf dem nächsten freien Port und meldet den tatsächlichen Port.
- **Prozessbaum**: Die Baumansicht öffnet standardmäßig vollständig ausgeklappt, damit Unterprozesse nicht verborgen bleiben.
- **Host-Zustand im Traffic**: Die Zustandsliste der Hosts erscheint als ausgerichtete Tabelle und bietet eine Schaltfläche, um von einem ausgewählten Host zu allen Hosts zurückzukehren.

## [2027.1.2-1](https://github.com/acc0mplish/GoodGood/compare/v2027.1.1...v2027.1.2-1) - 2027-01-01

### Fehlerbehebungen

- **Versionsanzeige**: Versionsnummern zeigen jetzt das Datum und die Ordnungszahl der Veröffentlichung an diesem Tag (zum Beispiel `2027.1.2-1`); Update-Prüfung und Erkennung stabiler Versionen folgen demselben Format.

## [2027.1.1](https://github.com/acc0mplish/GoodGood/compare/v2027.1.0...v2027.1.1) - 2027-01-01

### Neue Funktionen

- **Übersicht der Sicherheitsprüfung**: Stellen Sie die Kennzahlen zu Erfüllung, anfälligen, manuell zu prüfenden und behebbaren Elementen neben die Karte Prüfverlauf & Berichte in eine Zeile. Die Karte zeigt Prüfstandard, letzte Prüfung mit Berechtigung, die Änderung der Erfüllung zur vorherigen Prüfung und die Schaltflächen Bericht speichern, Maßnahmen zurücknehmen und Verlauf ansehen; im Verlauf stehen Prüfungen, Maßnahmen und gespeicherte Berichte. ([#123](https://github.com/acc0mplish/GoodGood/issues/123), [#124](https://github.com/acc0mplish/GoodGood/issues/124))
- **Einheiten der Datenträgerkapazität**: Wählen Sie unter Daten und Verlauf die Einheit für Datenträgervolumes, gespeicherte Verlaufsgröße und Ordnernutzung aus Automatisch, MB, MiB, GB und GiB. ([#130](https://github.com/acc0mplish/GoodGood/issues/130))
- **Ausnahmen der Sicherheitsprüfung**: Kennzeichnen Sie Elemente mit Ausnahmegrund in der Gesamtliste mit dem Abzeichen Ausnahme und entfernen Sie es beim Löschen des Grundes. ([#128](https://github.com/acc0mplish/GoodGood/issues/128))

### Fehlerbehebungen

- **Maßnahmen und Ausgabe der Sicherheitsprüfung**: Trennen Sie automatische Maßnahmen von manuell zu prüfenden Elementen in der Maßnahmenprüfung und zeigen Sie einen Hinweis, wenn nichts zum Anwenden ausgewählt ist. Entfernen Sie die Schaltfläche Drucken und lassen Sie das Feld Ausnahmegrund im HTML-Bericht leer weg, wenn kein Grund eingetragen ist. ([#125](https://github.com/acc0mplish/GoodGood/issues/125), [#126](https://github.com/acc0mplish/GoodGood/issues/126), [#127](https://github.com/acc0mplish/GoodGood/issues/127))
- **XLSX-Bericht**: Schreiben Sie die Blätter Übersicht, elementweise Ergebnisse und Maßnahmenverlauf als Text, lassen Sie Spalten ohne Werte weg und füllen Sie leere Zellen mit `-`, damit die Spalten ausgerichtet bleiben. Belegbilder bleiben nur im Berichtsordner sowie in HTML, PDF und HWPX.
- **Einstellungen und Dialoge**: Korrigieren Sie Titel und Beschreibung der übersetzten Beenden-Verknüpfung unter Start und Infobereich und öffnen Sie die Dialoge für Warnungsverlauf und Systemzustands-Snapshot. ([#129](https://github.com/acc0mplish/GoodGood/issues/129), [#131](https://github.com/acc0mplish/GoodGood/issues/131), [#135](https://github.com/acc0mplish/GoodGood/issues/135))
- **Prozesse und Verkehr**: Klappen Sie die Thread-Liste in den Prozessdetails standardmäßig ein, entfernen Sie die Namensspalte und begrenzen Sie die Höhe beim Aufklappen mit Scrollen. Starten Sie den Verkehrsproxy mit dem gespeicherten oder Standardport, wenn das Feld nach dem Stoppen leer ist. ([#133](https://github.com/acc0mplish/GoodGood/issues/133), [#134](https://github.com/acc0mplish/GoodGood/issues/134))
- **Aufräumen der Übersichtsseite**: Entfernen Sie die Übersichtsseite aus Navigation und Startseitenauswahl und öffnen Sie eine gespeicherte Übersichts-Startseite auf der Prozessseite. ([#132](https://github.com/acc0mplish/GoodGood/issues/132))

## [2027.1.0](https://github.com/acc0mplish/GoodGood/compare/v2026.12.5...v2027.1.0) - 2027-01-01

### Neue Funktionen

- **Portable-Aktualisierung**: Die portable Version lädt neue Versionen automatisch herunter und installiert sie beim Beenden. Nach der Aktualisierung startet sie die neue Version getrennt, damit sie nicht an die laufende Instanz übergeben wird; die automatische Installation beim Beenden lässt sich in den Einstellungen abschalten.
- **Prozessliste und Baum**: Wählen Sie mehrere Prozesse und wenden Sie Task beenden, Effizienzmodus, Priorität oder Anhalten gemeinsam an. Stellen Sie die Tiefe für automatisches Einklappen des Baums ein, zeigen Sie Summen der Unterprozesse an eingeklappten Eltern und nutzen Sie exakte Suche, `/regex/` und Hilfe zu Qualifikatoren. ([#96](https://github.com/acc0mplish/GoodGood/issues/96), [#101](https://github.com/acc0mplish/GoodGood/issues/101), [#102](https://github.com/acc0mplish/GoodGood/issues/102), [#107](https://github.com/acc0mplish/GoodGood/issues/107))
- **Prozessdetails mit Threads**: Die Prozessdetails zeigen die Thread-Liste mit CPU-Auslastung, Priorität und Status je Thread. Beim Schließen der Details wird das Lesen der Threads beendet. ([#112](https://github.com/acc0mplish/GoodGood/issues/112))
- **Monitore und Taskleiste**: Platzieren Sie den Taskleistenmonitor auf einem zweiten Monitor und stellen Sie Textkontrast, Farben und einen Hintergrundstreifen ein. Wählen Sie je Messwert Namen, Farbe, Nachkommastellen, Ausrichtung und Verwendet/Gesamt-Format und fügen Sie die Nutzung von P/E/LP-E-Kernen, die Nutzung je GPU-Engine und die Volume-Nutzung als Messwerte hinzu. Zeigen Sie beliebige Messwerte wie Temperatur, VRAM, Datenträger oder Akku im Zahlen-Symbol im Infobereich sowie die größten Prozesse im Desktop-Monitor und in der Karte beim Überfahren mit der Maus. ([#98](https://github.com/acc0mplish/GoodGood/issues/98), [#104](https://github.com/acc0mplish/GoodGood/issues/104), [#106](https://github.com/acc0mplish/GoodGood/issues/106), [#109](https://github.com/acc0mplish/GoodGood/issues/109), [#110](https://github.com/acc0mplish/GoodGood/issues/110), [#114](https://github.com/acc0mplish/GoodGood/issues/114), [#115](https://github.com/acc0mplish/GoodGood/issues/115))
- **Leistung, Verlauf und Einstellungen**: Wählen Sie das Übersichts-Dashboard als Startseite und ergänzen Sie eine Speicher-Treemap sowie das Einklappen logischer Prozessoren nach Kerntyp und L3-Cache-Gruppe. Zeigen Sie ein Abzeichen für steigenden Speicherbedarf in der Prozessliste des Verlaufs, prüfen Sie Dienstabhängigkeiten und beenden Sie abhängige Dienste gemeinsam, und sehen Sie sich den Speicherplatz je Ordner eines Volumes an. Speichern und wechseln Sie Profile mit den Voreinstellungen Arbeit, Spielen, Energiesparen und Server. ([#92](https://github.com/acc0mplish/GoodGood/issues/92), [#97](https://github.com/acc0mplish/GoodGood/issues/97), [#99](https://github.com/acc0mplish/GoodGood/issues/99), [#100](https://github.com/acc0mplish/GoodGood/issues/100), [#103](https://github.com/acc0mplish/GoodGood/issues/103), [#111](https://github.com/acc0mplish/GoodGood/issues/111), [#113](https://github.com/acc0mplish/GoodGood/issues/113))
- **Verkehrsdiagnose**: Teilen Sie jede Verkehrsanfrage in Namensauflösung, Verbindung, TLS, erste Antwort und Body-Empfang und zeigen Sie den Engpass; Fehler, wiederholte 5xx-Antworten, langsame Antworten und bald ablaufende Zertifikate werden zu Diagnosekarten mit Belegen und Gewissheit. Fassen Sie Fehlerquote und P50/P95/P99-Latenz je Domäne zusammen und speichern Sie eine inhaltsfreie Basislinie zur Bewertung von Änderungen. Ergänzen Sie bekannte Dienste, Maskierung sensibler Daten, eigene Diagnoseregeln, strukturiertes JSON und schreibgeschützten KI-Zugriff. ([#116](https://github.com/acc0mplish/GoodGood/issues/116), [#117](https://github.com/acc0mplish/GoodGood/issues/117), [#118](https://github.com/acc0mplish/GoodGood/issues/118), [#119](https://github.com/acc0mplish/GoodGood/issues/119), [#120](https://github.com/acc0mplish/GoodGood/issues/120), [#121](https://github.com/acc0mplish/GoodGood/issues/121), [#122](https://github.com/acc0mplish/GoodGood/issues/122))
- **Warnungen im Hintergrund**: Tritt eine Warnung bei ausgeblendetem oder minimiertem Fenster auf, erscheint eine Taskleisten-Sprechblase, die per Klick die Seite Leistung öffnet. In Ruhezeiten wird die Warnung nur im Warnverlauf ohne Hinweise und Sprechblasen gespeichert. ([#105](https://github.com/acc0mplish/GoodGood/issues/105))

## [2026.12.5](https://github.com/acc0mplish/GoodGood/compare/v2026.12.4...v2026.12.5) - 2026-12-31

### Neue Funktionen

- **KI-Zugriff und Aktionen**: Der Bestätigungsdialog für KI-Aktionen zeigt die Restzeit und schließt bei Ablauf, zeigt den aktuellen Wert neben der Änderung und setzt bei Prozessbeendigung den Fokus auf Ablehnen mit Unwiderruflich-Hinweis. Die KI-Zugriff-Einstellungen erlauben erneutes Verbinden nach Fehlern und zeigen die letzten Abfragen; bei ausgeblendetem GoodGood wird ein Vorschlag gemeldet. ([#76](https://github.com/acc0mplish/GoodGood/issues/76), [#77](https://github.com/acc0mplish/GoodGood/issues/77), [#78](https://github.com/acc0mplish/GoodGood/issues/78), [#79](https://github.com/acc0mplish/GoodGood/issues/79), [#80](https://github.com/acc0mplish/GoodGood/issues/80), [#84](https://github.com/acc0mplish/GoodGood/issues/84))
- **Prozessliste**: Prozesse oben anheften oder nur angeheftete anzeigen, schnelle Bedingungs-Chips (Administrator, unsigniert, Netzwerknutzung, Regelübereinstimmung) zum Hervorheben oder Ausblenden nutzen und benannte Such-, Sortier- und Spaltenvorlagen speichern. ([#86](https://github.com/acc0mplish/GoodGood/issues/86), [#87](https://github.com/acc0mplish/GoodGood/issues/87), [#94](https://github.com/acc0mplish/GoodGood/issues/94))
- **Prozessinspektion**: Ein Tab Verbindungen und Sockets ergänzt Threads, Handles, Module, Speicher und Umgebung und zeigt lauschende und verbundene Sockets des Prozesses. ([#88](https://github.com/acc0mplish/GoodGood/issues/88))
- **Nutzungsschwellen, Taskleiste und Warnungen**: Warn- und Gefahrenschwellen für CPU, GPU, Speicher, Datenträger und Netzwerk an einer Stelle festlegen, sodass Tabellenfarben, Warnungen und Diagrammlinien sie teilen, mit Stärke der Hervorhebung. Das Taskleistensymbol wählt die Metrik. Warnungen lassen sich für eine Stunde oder die Sitzung stummschalten und bieten obersten Prozess beenden, Regel hinzufügen oder Seite öffnen; die CPU-Temperatur wählt Mittelwert oder heißesten Kern. ([#89](https://github.com/acc0mplish/GoodGood/issues/89), [#90](https://github.com/acc0mplish/GoodGood/issues/90), [#91](https://github.com/acc0mplish/GoodGood/issues/91))
- **Verlauf und Diagramme**: Mit Umschalt+Ziehen im Verlaufsdiagramm Minimum, Mittelwert, Maximum und Zeiten des Bereichs sowie Bereiche über dem Schwellenwert anzeigen; Diagrammraster ein- oder ausschalten. ([#93](https://github.com/acc0mplish/GoodGood/issues/93), [#95](https://github.com/acc0mplish/GoodGood/issues/95))
- **Berichtsspeicherung**: Vor dem Speichern Endpfad, Inhalt und Originalwerte bestätigen, Unterordnernamen ändern und danach Status und Größe je Format, Hinweise auf fehlende Schriften sowie Schaltflächen zum Öffnen von HTML, PDF und HWPX sehen. ([#82](https://github.com/acc0mplish/GoodGood/issues/82), [#83](https://github.com/acc0mplish/GoodGood/issues/83))
- **Alle Protokollkanäle**: Nicht gelesene Kanäle aufklappen für Namen und Gründe und zu Berechtigungseinstellungen oder als Administrator wechseln. ([#81](https://github.com/acc0mplish/GoodGood/issues/81))
- **Website**: Die Website wird auf GitHub Pages bereitgestellt; die Startseiten-Demo ergänzt Kapitel zu KI-Zugriff und Prozessaktionen, Nur dieses Kapitel abspielen und die aktuelle Abdeckung. ([#85](https://github.com/acc0mplish/GoodGood/issues/85))

### Fehlerbehebungen

- **HWPX-Berichtsbilder**: Bilder in HWPX-Berichten wurden in Hancom Office nicht angezeigt; Bildausschnitt, Transparenz, Drehzentrum und leerer Textknoten wurden korrigiert.
- **Bildschirmnachweise der Sicherheitsprüfung**: PC-05 zeigt nur laufende Dienste der Leitlinie als Ein-Bildschirm-Liste, PC-06 fasst Programmzahl und Messenger-Kandidaten zusammen, PC-09 schneidet um das Kontrollkästchen zu, und PC-12 fügt einen Bildschirm zur automatischen Anmeldung hinzu.
- **Website-Texte**: Wartezeit, Kurvenvergleich und Beitragsstatistik zeigten auf der Startseite Code statt Zahlen; korrigiert.
## [2026.12.4](https://github.com/acc0mplish/GoodGood/compare/v2026.12.3...v2026.12.4) - 2026-12-31

### Neue Funktionen

- **Berichtsspeicherung**: Das Speichermenü ist jetzt eine einzige Aktion „Bericht speichern…“, die HTML-, CSV-, JSON-, PDF-, HWPX- und XLSX-Berichte mit Nachweisen je Element, angehängten und aufgenommenen Bildschirmen, Vorher-Nachher-Vergleichen und zugehörigen Protokollen im gewählten Ordner speichert. Auch das Speichern von Nachweisen über die Befehlszeile nutzt diese Formate. ([#71](https://github.com/acc0mplish/GoodGood/issues/71))
- **Protokollfilter**: Die Kanal- und Stufenfilter der Seite Protokolle erhalten Optionen „Alle“, um alle lesbaren Kanäle, alle Stufen und Sicherheitsprüfungsergebnisse auf einmal anzuzeigen.
- **KI-Zugriff**: In den Einstellungen können KI-Clients GoodGood über einen schreibgeschützten MCP-Server per stdio abfragen. Sie lesen Prozesse, Dienste, Autostart-Einträge, Verlauf und Prozessverlauf, Hardwaresensoren und freien Volumespeicher; die Einstellungsseite zeigt den Verbindungsstatus und die Einrichtungsbefehle für Clients. ([#72](https://github.com/acc0mplish/GoodGood/issues/72), [#73](https://github.com/acc0mplish/GoodGood/issues/73), [#74](https://github.com/acc0mplish/GoodGood/issues/74))
- **KI-Prozessaktionen**: Schlägt ein KI-Client Effizienzmodus, Priorität (ohne Echtzeit), CPU-Affinität oder das Beenden eines einzelnen Prozesses vor, zeigt GoodGood einen Bestätigungsdialog und die `--mcp`-Brücke führt die Aktion erst nach Zustimmung aus. Beide Berechtigungsschalter in den Einstellungen sind standardmäßig aus; vor der Ausführung prüft GoodGood PID, Startzeit und Pfad erneut. ([#75](https://github.com/acc0mplish/GoodGood/issues/75))

### Fehlerbehebungen

- **Taskleistensymbol**: Behoben, dass das angeheftete Taskleistensymbol nach einem Update beim alten Symbol blieb. Beim Start werden angeheftete Verknüpfungen mit dem Symbol der neuen ausführbaren Datei aktualisiert.
## [2026.12.3](https://github.com/acc0mplish/GoodGood/compare/v2026.12.2...v2026.12.3) - 2026-12-30

### Inkompatible Änderungen

- **Privilegierter Dienst**: Das Dienstprotokoll ist jetzt 14, um die CPU-Auslastungsgrenze von Prozessregeln zu übertragen. Das Installationsprogramm aktualisiert den Dienst mit der App; wenn nur die portable EXE ersetzt wird, installieren Sie den privilegierten Dienst unter Einstellungen → Berechtigungen neu.

### Neue Funktionen

- **Befehlspalette**: Drücken Sie auf jeder Seite Ctrl+K, um Seiten, laufende Prozesse, Dienste, lauschende Ports, Einstellungen und wichtige Befehle zu finden und auszuführen. Bedienung mit Pfeiltasten, Enter und Esc, ohne die Ctrl+F-Suche zu stören. ([#45](https://github.com/acc0mplish/GoodGood/issues/45))
- **Prozessliste**: Mit der Fensterauswahl ein Fenster auf dem Bildschirm wählen und den besitzenden Prozess finden. Neu gestartete und gerade beendete Prozesse werden kurz hervorgehoben; die Spalte für lauschende Ports und Dateistatus-Abzeichen (auf dem Datenträger fehlend, temporär unsigniert) werden angezeigt. ([#46](https://github.com/acc0mplish/GoodGood/issues/46), [#47](https://github.com/acc0mplish/GoodGood/issues/47), [#55](https://github.com/acc0mplish/GoodGood/issues/55), [#70](https://github.com/acc0mplish/GoodGood/issues/70))
- **Prozessprüfung**: Öffnet als angedocktes Panel unter der Liste statt als modales Dialogfeld, sodass Sie zwischen Prozessen wechseln können. Neu sind der Umgebungsvariablen-Tab, Audiowiedergabe mit Stummschaltung und Lautstärke sowie SHA-256-Berechnung, Kopieren und externer Abfragelink für die ausführbare Datei. ([#48](https://github.com/acc0mplish/GoodGood/issues/48), [#61](https://github.com/acc0mplish/GoodGood/issues/61), [#63](https://github.com/acc0mplish/GoodGood/issues/63), [#64](https://github.com/acc0mplish/GoodGood/issues/64))
- **Prozessregeln**: Regeln erhalten eine optionale CPU-Auslastungsgrenze (10–95 %), die über ein Windows-Job-Objekt durchgesetzt wird. ([#60](https://github.com/acc0mplish/GoodGood/issues/60))
- **Verlauf**: Ziehen Sie auf Verlaufskurven, um einen Bereich zu vergrößern, und zoomen Sie die Zeitachse mit Ctrl+Mausrad oder +/−. Der vergrößerte Bereich gilt einheitlich für Zeitpunktdetails und CSV-Export. ([#50](https://github.com/acc0mplish/GoodGood/issues/50))
- **Leistung**: Zeigt Minimal- und Maximalwerte der Sitzung je Sensor mit Zurücksetzen-Schaltflächen, Prozesse, die die gewählte GPU nutzen, und in der Datenträgeransicht Füllstandsbalken je Volume mit Warnungen bei wenig Speicherplatz. ([#53](https://github.com/acc0mplish/GoodGood/issues/53), [#54](https://github.com/acc0mplish/GoodGood/issues/54), [#66](https://github.com/acc0mplish/GoodGood/issues/66))
- **Datenträger und Geräte**: Datenträgerdetails erhalten eine Schaltfläche zum Kopieren der SMART-Zusammenfassung und einen täglichen Änderungsverlauf; die Geräteseite diagnostiziert alte und doppelte DriverStore-Pakete und deren Speicherbelegung. ([#67](https://github.com/acc0mplish/GoodGood/issues/67), [#68](https://github.com/acc0mplish/GoodGood/issues/68))
- **Verbindungen**: Verbindungen lassen sich nach App oder Prozess gruppieren; neu geöffnete Verbindungen werden kurz hervorgehoben. ([#52](https://github.com/acc0mplish/GoodGood/issues/52))
- **Protokolle**: Mehrere .evtx-Dateien zeitlich zusammengeführt öffnen, die angezeigte Zeitzone wechseln und Filtervoreinstellungen speichern. Textprotokolle erhalten eine geteilte Liste übereinstimmender Zeilen, Zeilenlesezeichen und mehrere Hervorhebungen. ([#56](https://github.com/acc0mplish/GoodGood/issues/56), [#57](https://github.com/acc0mplish/GoodGood/issues/57))
- **Datenverkehr**: .har-Dateien zur Offline-Ansicht importieren, Anfragen erneut senden und Kopfzeilen sowie Inhalte zweier Anfragen vergleichen. ([#58](https://github.com/acc0mplish/GoodGood/issues/58))
- **Container**: Container werden nach Compose-Projekt gruppiert; ein schreibgeschütztes Detailpanel zeigt Ports, Mounts, Netzwerke, Neustartrichtlinie und aktuelle Nutzung. ([#59](https://github.com/acc0mplish/GoodGood/issues/59))
- **Warnungen und Desktop**: Fügt Schwellenwertwarnungen für Ressourcen mit Dauerbedingung und Warnungsverlauf, einen zeitgesteuerten Wachhalten-Timer und das automatische Ausblenden des Desktop-Monitors bei einer Vollbild-App hinzu. Das optionale globale Kürzel zum sofortigen Beenden der Vordergrund-App ist standardmäßig aus. ([#51](https://github.com/acc0mplish/GoodGood/issues/51), [#62](https://github.com/acc0mplish/GoodGood/issues/62), [#49](https://github.com/acc0mplish/GoodGood/issues/49), [#69](https://github.com/acc0mplish/GoodGood/issues/69))
- **Systemstatus-Snapshot**: Vergleicht einen Basis-Snapshot mit dem aktuellen Zustand und zeigt hinzugefügte, entfernte und geänderte Startelemente, Dienste, lauschende Ports und Prozesse; Snapshots lassen sich als JSON speichern und laden. ([#65](https://github.com/acc0mplish/GoodGood/issues/65))

### Fehlerbehebungen

- **Prüfbericht**: Speichern und Drucken enthalten nun angehängte Bildschirme und aufgenommene Windows-Bildschirme, und die Speicheraktionen sind in einem Menü zusammengefasst. Schwachstellen- und manuelle Einträge akzeptieren eine Ausnahmebegründung; das Hängenbleiben beim Drucken und die Rückkehr aus einer Protokolleintrag-Ansicht wurden behoben.
- **Nachweisbilder**: Das Wasserzeichen besteht nur noch aus drei Markierungen entlang der Diagonale; Speicherdialoge erscheinen über dem Hauptfenster und funktionieren auch beim zweiten Speichern.
- **Behebungsprüfung**: Das Dialogfeld zur Behebungsprüfung ist 30 % breiter, damit Liste und Vorher/Nachher-Werte mehr Platz haben.

## [2026.12.2](https://github.com/acc0mplish/GoodGood/compare/v2026.12.1...v2026.12.2) - 2026-12-29

### Neue Funktionen

- **Geräte-Seite**: Zeigt verbundene Geräte, Treiberprobleme sowie Angaben zu Mainboard, BIOS, CPU und Speichermodulen nach Art und vergleicht aktuelle und unterstützte USB- und PCIe-Geschwindigkeiten, um langsame Verbindungen zu erkennen. Einträge lassen sich filtern und sortieren, der Geräte-Manager öffnen und Hardware-IDs kopieren. ([#35](https://github.com/acc0mplish/GoodGood/issues/35), [#36](https://github.com/acc0mplish/GoodGood/issues/36), [#37](https://github.com/acc0mplish/GoodGood/issues/37), [#38](https://github.com/acc0mplish/GoodGood/issues/38))
- **Gerätestruktur und Verlauf**: Zeigt Controller, Hubs, Anschlüsse und Geräte als Baum sowie leere USB-Anschlüsse und den Trennungsverlauf externer Speichergeräte. Der Verlauf wird in den Einstellungen aktiviert, 30 Tage aufbewahrt und erlaubt den Sprung zum selben Gerät auf den Seiten Leistung und Protokolle. ([#40](https://github.com/acc0mplish/GoodGood/issues/40))
- **Geräteliste speichern**: Speichert die Geräteliste als CSV oder HTML und gibt sie auf Servern ohne Oberfläche mit `--cli devices` aus oder speichert sie. Seriennummern, Bluetooth-Adressen, Computernamen und vom Benutzer vergebene Namen werden standardmäßig weggelassen. ([#39](https://github.com/acc0mplish/GoodGood/issues/39))
- **Prüfungsbehebung**: Aus dem Menü oder den Details eines Prüfungseintrags lässt sich ein Prüffenster öffnen, das nur diesen Eintrag auswählt, um die Änderung anzuwenden oder rückgängig zu machen. Die Behebungsfunktion ist in ausgelieferten Builds standardmäßig enthalten. Manuell geprüfte Einträge können ebenfalls nach Bestätigung eines Warnhinweises behoben werden. ([#34](https://github.com/acc0mplish/GoodGood/issues/34), [#43](https://github.com/acc0mplish/GoodGood/issues/43))
- **Einstellungen exportieren und importieren**: Exportiert und importiert geänderte Einstellungen und Bildschirmanordnungen als `.json`-Datei, auch über die Befehlszeile. Änderungen wirken nach dem Import sofort auf den aktuellen Bildschirm. ([#18](https://github.com/acc0mplish/GoodGood/issues/18))
- **Autostart-Orte**: Zeigt geplante Aufgaben und erweiterte Autostart-Orte wie RunOnce, Winlogon, AppInit_DLLs und Bildausführungsoptionen schreibgeschützt an. ([#20](https://github.com/acc0mplish/GoodGood/issues/20), [#32](https://github.com/acc0mplish/GoodGood/issues/32))
- **Verwaltung des Verlaufs**: Exportiert den System- und Prozessverlauf eines gewählten Zeitraums als zwei CSV-Dateien und komprimiert ältere Verlaufsdateien im Hintergrund, um Speicherplatz zu sparen. ([#21](https://github.com/acc0mplish/GoodGood/issues/21), [#33](https://github.com/acc0mplish/GoodGood/issues/33))
- **Prozesssignaturen und Speicherabbilder**: Zeigt den Status der digitalen Signatur der ausführbaren Datei in Prozesstabelle und Details und erstellt und speichert Speicherabbilder von Prozessen. ([#19](https://github.com/acc0mplish/GoodGood/issues/19), [#22](https://github.com/acc0mplish/GoodGood/issues/22))
- **Dienste und Netzwerkdetails**: Unterscheidet Kerntreiber auf der Dienste-Seite und zeigt Subnetz-Präfixlänge, Standardgateway und DNS-Server in den Netzwerkdetails. iSCSI-Datenträger zeigen nun den richtigen Verbindungstyp. ([#23](https://github.com/acc0mplish/GoodGood/issues/23), [#30](https://github.com/acc0mplish/GoodGood/issues/30), [#31](https://github.com/acc0mplish/GoodGood/issues/31))
- **Erfassung im Ruhezustand**: Stoppt die Erfassung während Modern Standby und setzt sie nach dem Aufwachen sofort fort. In Remotedesktop-Sitzungen wird sie nicht gestoppt. ([#17](https://github.com/acc0mplish/GoodGood/issues/17))
- **Einstellungen und Hinweise**: Ordnet Einstellungskarten in breiten Fenstern in zwei Spalten an und kürzt lange Hinweistexte, wobei Details in Kurzhinweise verschoben werden. ([#1](https://github.com/acc0mplish/GoodGood/issues/1), [#2](https://github.com/acc0mplish/GoodGood/issues/2))

- **Prüfbericht-Formate**: Speichert die Ergebnisse der Sicherheitsprüfung in sechs Formaten – HTML, JSON, CSV, PDF, HWPX und XLSX – und druckt sie. Berichte können Nachweisbilder je Eintrag sowie angehängte oder aufgenommene Screenshots enthalten und nutzen dieselben Farben und dieselbe Struktur wie der HTML-Bericht. Wird in den Einstellungen unter „Schriftart“ Pretendard oder Freesentation gewählt, gilt dieselbe Schriftart für Bildschirm und Berichte.
### Fehlerbehebungen

- **Bildschirmnavigation**: Fügt in der Prüfungs-Liste eine Schaltfläche für die Übersicht hinzu und erlaubt der Protokollseite nach dem Öffnen eines Eintrags die Rückkehr zur Hauptansicht über die Ansichtsauswahl. ([#41](https://github.com/acc0mplish/GoodGood/issues/41), [#42](https://github.com/acc0mplish/GoodGood/issues/42))
- **Privilegierter Dienst**: Stärkt die Aufruferprüfung sowie die Aufräum- und Wiederherstellungsbehandlung des Dienstes. ([#10](https://github.com/acc0mplish/GoodGood/issues/10))
- **Kernel-Sensoren**: Behebt das Systemweite Einfrieren bei der Sensorerkennung auf manchen Mainboards und die falsche Größe der AMD-SMU-Tabelle. ([#5](https://github.com/acc0mplish/GoodGood/issues/5), [#11](https://github.com/acc0mplish/GoodGood/issues/11))
- **Nicht antwortende Datenträger**: Behebt, dass ein nicht antwortender Datenträger die gesamte Erfassung stoppte. ([#8](https://github.com/acc0mplish/GoodGood/issues/8))
- **Fenster und Beenden**: Behebt den Zustand ohne Antwort beim Beenden mit offenem Fenster, wachsende Handles bei gestopptem Desktop-Compositor und den ausgeblendeten Dateidialog, der das Hauptfenster blockierte. ([#7](https://github.com/acc0mplish/GoodGood/issues/7), [#24](https://github.com/acc0mplish/GoodGood/issues/24), [#25](https://github.com/acc0mplish/GoodGood/issues/25))
- **Erhöhter Start und nicht interaktive Sitzungen**: Behebt den abnormalen Beendigungszustand in Sitzungen ohne Desktop und das Fehlschlagen beim Öffnen von Ordnern und Dokumenten bei neuem Task mit Administratorrechten. ([#6](https://github.com/acc0mplish/GoodGood/issues/6), [#15](https://github.com/acc0mplish/GoodGood/issues/15))
- **Dienst-Neustart**: Startet den Dienst nach unerwartetem Ende automatisch neu und verhindert, dass der alte Dienst während Aktualisierung oder Deinstallation wiederkehrt. ([#16](https://github.com/acc0mplish/GoodGood/issues/16))
- **Netzwerkerfassung pro Prozess bei mehreren Benutzern**: Behebt, dass sich die Netzwerkerfassung pro Prozess bei mehreren Benutzern mit Administratorrechten gegenseitig unterbrach. ([#14](https://github.com/acc0mplish/GoodGood/issues/14))
- **Anzeige der Autostart-Programme**: Behebt ausgeblendete Einträge nach sehr langen Einträgen sowie abgeschnittene große Werte und lange Befehlspfade. ([#12](https://github.com/acc0mplish/GoodGood/issues/12))
- **Datenschutz in Diagnoseprotokollen und Einstellungsdateien**: Hält Kontonamen, Computernamen und Geräteseriennummern aus Diagnoseprotokollpfaden sowie Export- und Importdateien der Einstellungen heraus. ([#13](https://github.com/acc0mplish/GoodGood/issues/13), [#18](https://github.com/acc0mplish/GoodGood/issues/18))
- **Hardwareanzeige**: Behebt fehlende Temperaturen bei manchen NVMe- und SATA-Datenträgern und einen stehenden Lüfter einer Grafikkarte, der als 0 RPM angezeigt wurde. ([#27](https://github.com/acc0mplish/GoodGood/issues/27), [#28](https://github.com/acc0mplish/GoodGood/issues/28), [#29](https://github.com/acc0mplish/GoodGood/issues/29))
- **Netzwerkstatus von Prozessen**: Zeigt den Grund an, wenn die Netzwerkerfassung pro Prozess fehlschlägt, und nimmt die Erfassung wieder auf, sobald ein Slot für eine Ablaufverfolgungssitzung frei wird. ([#26](https://github.com/acc0mplish/GoodGood/issues/26))
- **Geräteliste speichern**: Gleicht Gerätegruppen und Anzahlen zwischen Bildschirm, gespeicherten Dateien und Befehlszeilenausgabe an, hält Lesezeit und Bluetooth-Modell in gespeicherten Dateien fest und beurteilt die Speichergeschwindigkeit auf virtuellen Maschinen nicht. ([#36](https://github.com/acc0mplish/GoodGood/issues/36), [#37](https://github.com/acc0mplish/GoodGood/issues/37), [#39](https://github.com/acc0mplish/GoodGood/issues/39), [#40](https://github.com/acc0mplish/GoodGood/issues/40))
- **Einstellungsimport, Autostart und Verlaufsexport**: Wendet importierte Einstellungen sofort auf den aktuellen Bildschirm an, hält Autostart-Abfragen auf Netzwerkpfaden innerhalb des Zeitlimits und tauscht beide Verlaufsexportdateien gemeinsam aus. ([#18](https://github.com/acc0mplish/GoodGood/issues/18), [#20](https://github.com/acc0mplish/GoodGood/issues/20), [#32](https://github.com/acc0mplish/GoodGood/issues/32), [#33](https://github.com/acc0mplish/GoodGood/issues/33))
- **Abhängigkeitssicherheit**: Aktualisiert heapless, serde_json und url auf Versionen mit behobenen Sicherheitshinweisen. ([#9](https://github.com/acc0mplish/GoodGood/issues/9))
- **Prüfungsnachweise**: Erfasst die Windows-Bildschirme für PC-06, PC-07, PC-09, PC-10, PC-13, PC-14 und PC-17 automatisch und zentriert die ausgewählte Zeile in Listen.
- **Updates**: Update-Prüfung und -Download verbinden sich direkt mit GitHub; die Beschleunigungs-Proxy-Einstellungen entfallen. Wird die Update-Information nicht gefunden, erscheint statt eines HTTP-Fehlers eine Erklärung.
- **Traffic-Proxy-Port**: Das Portfeld liest den Port jetzt auch aus einer Adresse (`127.0.0.1:8080`) oder alten gespeicherten Werten korrekt und der Standardport ist jetzt 4663. Jeder Port von 1 bis 65535 kann verwendet werden.

### Bekannte Einschränkungen

- **Behebung von Schwachstellen**: Die Behebung ändert und widerruft nur Sicherheitseinstellungen und installiert keine Windows-Updates. Anwenden und Rückgängigmachen wurden noch nicht auf einem echten Server oder in einer virtuellen Maschine getestet. ([#34](https://github.com/acc0mplish/GoodGood/issues/34))
- **Geräte-Seite**: Echte Gerätebenachrichtigungen beim Anschließen und Entfernen, Trennungsverlauf nach Ruhezustand oder Abziehen sowie Geschwindigkeitsbeurteilungen auf virtuellen Maschinen und unterschiedlicher Hardware müssen noch in einer echten Umgebung geprüft werden. ([#40](https://github.com/acc0mplish/GoodGood/issues/40))
- **Windows Server**: Die Prüfungs-, Protokoll- und Geräte-Seiten wurden nur unter Windows 11 getestet. Windows Server und Domänenumgebungen wurden noch nicht geprüft.
- **Docker in WSL**: Docker-Engines innerhalb von WSL werden nicht angezeigt.

## 2026.12.1 - 2026-12-27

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

### Bekannte Einschränkungen

- **Behebung von Schwachstellen**: Diese Version unterstützt nur Prüfung und Nachweise. Die Funktion, die Einstellungen zur Behebung ändert, ist nicht enthalten.
- **Windows Server**: Sicherheitsprüfung und Protokollseite wurden nur unter Windows 11 getestet. Tests unter Windows Server und in einer Domäne stehen noch aus.
- **Docker in WSL**: Docker-Engines, die in WSL laufen, werden nicht angezeigt.

### Sonstiges

- **Herkunft und Lizenz**: GoodGood ist eine geänderte Version von [Argus](https://github.com/Ray-lea/Argus). Es steht wie das Original unter der Lizenz AGPL-3.0-or-later.
