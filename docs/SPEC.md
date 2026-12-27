# Keel – Spezifikation (Entwurf)

Stand: 18.12.2026

## 1. Vision und Umfang

Keel ist eine zentrale Desktop-App für Entwickler. Das erste Modul ist ein vollwertiger Git-Client. Sein Schwerpunkt ist die Arbeit mit **vielen Repositories gleichzeitig**. Das zweite Modul startet und beobachtet ASP.NET-Server (Kapitel 8).

### Harte Vorgaben

| Vorgabe | Festlegung |
| --- | --- |
| Sprache / UI | Rust und GPUI |
| Git-Anbindung | ausschließlich die installierte `git`-CLI |
| Zugangsdaten | vorhandene Anmeldungen werden genutzt, die App speichert nichts; nur eine SSH- oder GPG-Passphrase wird bei Bedarf durchgereicht (3.2) |
| Plattformen | macOS und Windows |

### Nicht-Ziele (erste Version)

- Kein Linux-Build (nicht angefragt, wird aber auch nicht aktiv verbaut).
- Keine Hosting-Integration (Pull Requests, Issues, CI). Ausnahme: Die Seite „Benachrichtigungen“ liest GitHub-Benachrichtigungen und GitLab-To-dos über `gh` und `glab` mit deren Anmeldung (nur lesen, nichts gespeichert).
- Keine eigene Zugangsdatenverwaltung, kein eigener SSH-Client.
- Keine IDE: Editiert wird nur im Kontext von Git (Diff, Konflikt, Working Tree).
- Weitere eingebaute Dev-Module über das Server-Modul hinaus kommen später und werden dann entworfen. Zusätzliche, auch private Funktionen kommen als Plugins, die zur Laufzeit geladen werden (`PLUGINS.md`). Das Git-Modul bleibt eingebaut; das Server-Modul ist seit 2026-12-21 das mitgelieferte Plugin `keel-dotnet` (`PLUGINS.md`, Abschnitt 10).

## 2. Funktionale Anforderungen

### 2.0 Fensteraufbau

- Links eine Seitenleiste: Seiten wie Übersicht und Einstellungen, darunter ein Abschnitt mit den einzelnen Repos, je mit Kurzstatus dahinter (Konflikt/laufende Operation, ahead/behind, Zahl der Änderungen).
- Unter den Repos ein eigener, einklappbarer Abschnitt **Server** mit den gespeicherten Gruppen (8.4.1).
- Der Hauptbereich arbeitet wie ein Browser mit Tabs. Ein Klick in der Seitenleiste öffnet den Tab oder springt zum bereits offenen.

### 2.1 Repositories hinzufügen

- Einzelnes Repo wählen, mehrere Ordner auf einmal wählen oder per Drag & Drop.
- **Ordner scannen:** Die App findet alle Repos darunter und zeigt sie als Auswahlliste (standardmäßig alle angehakt).
  - `.git` kann ein Verzeichnis oder eine Datei sein (Worktree, Submodul).
  - Verknüpfte Worktrees werden unter ihrem Haupt-Repo gruppiert, Submodule nicht einzeln aufgenommen.
  - Maximale Tiefe (Vorschlag: 5), `node_modules`, `target` und ähnliche werden übersprungen, Symlink-Schleifen abgefangen.
  - Bare Repos werden ignoriert.
- Gescannte Ordner werden gemerkt und lassen sich erneut scannen.
- Repos lassen sich gruppieren (Vorschlag: nach Quellordner) und aus der App entfernen, ohne Dateien zu löschen.

### 2.2 Repo-Übersicht

Die Übersicht hat den Umschalter **Git | Server** (8.4.2). Unter **Git** steht eine Tabelle mit allen Repos:

- Name, Pfad, aktueller Branch oder Detached HEAD
- ahead/behind gegenüber Upstream
- geänderte, ungetrackte und konfliktbehaftete Dateien
- laufende Operation (Merge, Rebase, Cherry-Pick)
- Zeit des letzten Fetch, Ergebnis der letzten Aktion

Filtern, sortieren, Mehrfachauswahl.

**Sammelaktionen** auf Auswahl oder alle:

| Aktion | Verhalten |
| --- | --- |
| Fetch | `fetch --all --prune` (Prune abschaltbar) |
| Pull | Standard `--ff-only`; Merge oder Rebase wählbar |
| Branch wechseln | Branchname eingeben oder aus der Vereinigung aller Branches wählen; Repos ohne diesen Branch werden übersprungen; existiert nur der Remote-Branch, wird ein Tracking-Branch angelegt |

Regeln für Sammelaktionen:

- Begrenzte Parallelität (Vorschlag: 8), Fortschritt je Repo, abbrechbar.
- Ein Fehler stoppt die anderen nicht. Am Ende steht je Repo: erledigt, übersprungen (mit Grund) oder fehlgeschlagen (mit Git-Ausgabe) und „erneut versuchen“.
- Kein automatisches Stash; ein Stash erfolgt nur auf ausdrückliche Wahl. Der Sammel-Pull versucht auch Repos mit lokalen Änderungen; wo sie im Weg stehen, fragt Keel nach dem Lauf einmal und wiederholt den Pull für die gewählten Repos mit `--autostash`. Der Branchwechsel versucht es ebenso: Git nimmt lokale Änderungen mit; wo sie im Weg stehen, fragt Keel und wechselt mit Stash und `stash pop --index`.
- Wird ein Push abgewiesen, weil der Branch zurückliegt, bietet Keel „Pull, dann Push“ an (bei „ff-only“ mit Rebase).
- „Offenes“ zeigt nur Repos mit Konflikten, laufender Operation oder nicht gepushten Commits.
- Pull in einem einzelnen Repo: Git entscheidet über lokale Änderungen. Stehen sie im Weg, fragt Keel und wiederholt den Pull mit `--autostash`. Konflikte bleiben zum Lösen in der Konfliktansicht stehen (beim Sammel-Pull wird abgebrochen). Der Pfeil neben „Pull“ führt jeden Modus einmalig aus.

### 2.3 Git-Standardfunktionen (Einzel-Repo)

- Status, Stagen/Unstagen auf Datei-, Hunk- und Zeilenebene, Verwerfen (mit Bestätigung)
- Commit, Amend, Sign-off; Signierung folgt der Git-Konfiguration
- Fetch, Pull, Push (inkl. Upstream setzen und `--force-with-lease`, nie blankes `--force`)
- Branches: anlegen, wechseln, umbenennen, löschen, Upstream setzen
- Merge, Rebase, Cherry-Pick, Revert, Reset (soft/mixed/hard mit Bestätigung)
- Tags, Stashes, Remotes verwalten
- Clone und Init
- Dateihistorie und Blame

### 2.4 Interaktives Mergen und Konflikte

- Merge-Dialog mit Vorschau: betroffene Commits, Dateien und erwartete Konflikte, ohne den Working Tree anzufassen (`git merge-tree --write-tree`).
- Optionen: fast-forward, `--no-ff`, `--squash`.
- Konfliktansicht: Liste der Konfliktdateien, je Konflikt **Current / Incoming / Beide** übernehmen, rückgängig machen oder manuell im Editor bearbeiten.
- Merge-Editor, aus der Konfliktansicht: Current, bearbeitbares Ergebnis und Incoming nebeneinander; Speichern erst, wenn jeder Konflikt behandelt ist. Eine Einstellung öffnet ihn gleich beim Auswählen der Datei (Standard: aus).
- Danach Datei als gelöst markieren (`git add`), fortsetzen oder abbrechen.
- Gilt ebenso für Konflikte aus Rebase, Cherry-Pick, Revert und Stash-Pop.
- Die Seiten werden nach der laufenden Operation beschriftet (Branch- und Commit-Namen), nicht als „ours/theirs“: Beim Rebase ist „Current“ der Upstream und „Incoming“ der eigene Commit.
- Binär- und Lösch-/Änderungs-Konflikte: Auswahl einer Seite auf Dateiebene.

### 2.5 Interaktiver Rebase

Commits per Drag & Drop umsortieren; pick, reword, edit, squash, fixup, drop.

### 2.6 Worktrees

- Auflisten, anlegen (neuer oder bestehender Branch, Zielpfad), entfernen, sperren, prunen.
- Jeder Worktree lässt sich wie ein Repo öffnen.
- Entfernen mit ungespeicherten Änderungen nur nach ausdrücklicher Bestätigung.

### 2.7 History-Graph

- Commit-Graph mit Lanes, Branch-/Tag-/HEAD-Labels, Autor, Datum, Betreff.
- Alle Refs oder ausgewählte Branches; Suche nach Text, Autor, Pfad, Hash.
- Commit-Details mit Dateiliste und Diff; zwei Commits vergleichen.
- Kontextmenü: Checkout, Branch/Tag anlegen, Cherry-Pick, Revert, Reset, Rebase.
- Lädt seitenweise und rendert virtualisiert.

### 2.8 Diff-Ansicht und Editor

- Unified und Side-by-Side, Syntax-Highlighting, Hervorhebung innerhalb der Zeile, Kontext auf- und zuklappen.
- **Read-only** für Commits, Historie und Stashes.
- **Editierbar** für den Working Tree: links der Vergleichsstand (read-only), rechts die Datei zum Bearbeiten, synchrones Scrollen, Speichern, Undo/Redo.
- Zeilenenden, Encoding und fehlender Zeilenumbruch am Ende bleiben beim Speichern erhalten. Nicht-UTF-8- und Binärdateien sind nur lesbar.
- Ändert sich die Datei währenddessen außerhalb der App, wird vor dem Überschreiben nachgefragt.

### 2.9 Dateianzeige

Überall, wo die App Dateiinhalte zeigt (Working Tree, Commit, Historie, Stash), richtet sich die Ansicht nach dem Dateityp:

| Typ | Anzeige |
| --- | --- |
| Text | Diff-Ansicht und Editor wie in 2.8 |
| Bild (PNG, JPEG, GIF, WebP, BMP, SVG) | Bildvorschau mit Zoom, Abmessungen und Dateigröße; SVG ist auf Text umschaltbar |
| Binär (alles andere) | Hex-Viewer: Offset, Hex-Bytes, ASCII-Spalte; nur lesend |

- Als binär gilt, was Git so einstuft (Attribute bzw. NUL-Byte am Dateianfang). Bekannte Bildformate werden vorher erkannt.
- Der Hex-Viewer rendert virtualisiert und lädt nur den sichtbaren Ausschnitt, auch große Dateien blockieren die UI nicht. Er ist ein Eigenbau.
- Ältere Stände kommen aus `git cat-file`.
- **Geänderte Bilder** werden Alt und Neu nebeneinander gezeigt, je mit Abmessungen und Dateigröße. Bei neuen oder gelöschten Bildern erscheint nur die vorhandene Seite.

### 2.10 Submodule

- Submodule bekommen keine eigene Zeile in der Übersicht und laufen nicht in Sammelaktionen mit.
- Die Zeile des Haupt-Repos zeigt an, wenn ein Submodul fehlt, geändert ist oder nicht auf dem eingetragenen Stand steht.
- „Submodule aktualisieren“ (`git submodule update --init --recursive`) nur auf ausdrückliche Wahl, auch für eine Mehrfachauswahl.
- „Submodul als Repo öffnen“ gibt Zugriff auf alle Git-Funktionen im Submodul.

## 3. Git-Anbindung

### 3.1 Aufruf

Ein zentraler Runner für alle Git-Prozesse:

- Argumente als Liste, nie über eine Shell. `--` vor Pfaden; Ref-Namen, die mit `-` beginnen, werden abgelehnt.
- `stdin` geschlossen (außer bei Patch-Übergabe), Timeout und Abbruch je Aufruf. Netzwerkoperationen bekommen ein großzügiges Timeout.
- Kein Aufruf darf einen Editor öffnen: `GIT_EDITOR` zeigt immer auf das Hilfsprogramm der App (oder der Aufruf nutzt `-m`, `-F`, `--no-edit`), dazu `GIT_MERGE_AUTOEDIT=no`. Das betrifft u. a. `rebase --continue`, `cherry-pick --continue` und den Commit nach einem Konflikt.
- Nur maschinenlesbare Ausgabe parsen (`--porcelain`, `-z`, eigene `--format`), nie lokalisierte Meldungen.
- Hintergrund-Abfragen mit `--no-optional-locks`, damit sie den eigenen Terminal-Befehlen nicht in die Quere kommen.
- Schreibende Operationen laufen je Repo nacheinander (Worktrees desselben Repos teilen sich die Sperre).
- Windows: Prozesse ohne Konsolenfenster starten (`CREATE_NO_WINDOW`).
- Alles läuft im Hintergrund, die UI blockiert nie. Veraltete Ergebnisse werden verworfen.
- Ein einsehbares Befehlsprotokoll zeigt jeden Aufruf mit Exit-Code und Ausgabe (Zugangsdaten in URLs geschwärzt).

**Mindestversion:** Git 2.38 (wegen `merge-tree --write-tree`). Die App prüft das beim Start; der Pfad zu `git` ist einstellbar.

| Zweck | Befehl (Kern) |
| --- | --- |
| Status | `status --porcelain=v2 --branch -z` |
| History | `log --topo-order --format=…` (Parents für den Graphen) |
| Refs | `for-each-ref --format=…` |
| Diff | `diff --no-color --no-ext-diff` |
| Hunk/Zeilen stagen | Patch erzeugen, `apply --cached` |
| Worktrees | `worktree list --porcelain -z` |

### 3.2 Bestehende Anmeldungen (MUSS)

Die App liest und speichert **keine** Zugangsdaten; einzige Berührung ist das Durchreichen einer SSH- oder GPG-Passphrase. Sie startet `git` so, dass Credential Helper, SSH-Konfiguration, SSH-Agent und Signierschlüssel wie im Terminal wirken (Ausnahme: statt eines Terminal-Pinentrys fragt die App selbst, siehe unten).

- **Umgebung:** Eine aus dem Finder gestartete macOS-App erbt die Shell-Umgebung nicht. Beim Start wird deshalb die Umgebung einer interaktiven Login-Shell eingelesen (`$SHELL -i -l -c`, Ausgabe von `env -0` zwischen eindeutigen Markern, Timeout von wenigen Sekunden), damit auch Exporte aus `~/.zshrc` gelten (`PATH`, `SSH_AUTH_SOCK`, …). Sonst fehlen z. B. `gh auth git-credential`, git-lfs oder ein alternativer SSH-Agent.
- **Windows:** Git for Windows mit Git Credential Manager wird genutzt, wie es konfiguriert ist.
- **Nicht überschreiben:** `GIT_SSH`, `GIT_SSH_COMMAND`, `credential.helper` und `core.sshCommand` bleiben unangetastet.
- **Nie unsichtbar hängen:** `GIT_TERMINAL_PROMPT=0`, dazu `SSH_ASKPASS`/`GIT_ASKPASS` auf ein Hilfsprogramm der App (`SSH_ASKPASS_REQUIRE=force`), das jede Rückfrage an die App meldet. Ein eigenes Askpass-Programm des Nutzers bleibt in Kraft: `GIT_ASKPASS` überschreibt `core.askPass`, deshalb setzt die App die Variable nicht, wenn eines von beiden konfiguriert ist (ebenso bei `SSH_ASKPASS`). Dann greift nur das Timeout.
- **SSH-Passphrase durchreichen:** Die App zeigt einen Dialog mit Repo und Key und gibt die Eingabe über das Hilfsprogramm an SSH weiter. Nichts wird gespeichert, zwischengespeichert oder protokolliert. Solange der Dialog offen ist, ruht das Timeout.
- **GPG-Passphrase durchreichen:** Die App ist für git das `gpg.program`. `gpg` signiert zuerst wie eingerichtet, aber ohne Terminal: ein grafisches Pinentry (auch mit Keychain) fragt wie gewohnt. Nur wo ein Terminal-Pinentry (`curses`, `tty`) oder gar keines da ist, fragt die App selbst (bei falscher Eingabe höchstens dreimal). Ein vom Repository selbst gesetztes `gpg.program` bleibt unberührt.
  - Bei Sammelaktionen erscheinen die Dialoge nacheinander, mit „Überspringen“ und „Alle abbrechen“. Ohne SSH-Agent bedeutet das eine Eingabe je Aufruf.
- **Andere Rückfragen** (Passwort, Host-Key) werden abgelehnt. Die App erkennt sie am Text der Rückfrage und zeigt einen Hinweis, ohne Fehlermeldungen zu parsen.
- **Sammelaktionen:** `GCM_INTERACTIVE=never`, damit nicht für viele Repos Anmeldefenster aufgehen. Beim erneuten Versuch eines einzelnen Repos darf der Credential Manager sein eigenes Fenster öffnen.

**Abnahmekriterium:** Jedes Remote, bei dem `git fetch` im Terminal ohne Eingabe funktioniert, funktioniert auch in der App ohne Eingabe (HTTPS mit Keychain/GCM, SSH mit Agent), auf beiden Plattformen. Ein SSH-Key mit Passphrase ohne Agent funktioniert über den Dialog.

### 3.3 Vertrauen in gescannte Repos

Die Konfiguration eines Repos kann Git dazu bringen, Programme auszuführen (z. B. `core.fsmonitor`, Hooks, Filter). Deshalb: Scan und Statusabfragen laufen mit `core.fsmonitor=false`, `safe.directory` wird nie automatisch gesetzt, und die Auswahlliste nach dem Scan ist die Stelle, an der der Nutzer fremde Repos abwählt. Hooks bei Commit, Push usw. laufen wie im Terminal.

## 4. Technische Architektur

### 4.1 UI-Stack

| Baustein | Wahl |
| --- | --- |
| UI-Framework | GPUI |
| Komponenten | [`gpui-kit`](https://github.com/longbridge/gpui-kit) 1.0 (Apache-2.0), exakt gepinnt; bringt die passende GPUI-Version mit |
| Highlighting | Tree-sitter über die Komponentenbibliothek |

Aus der Bibliothek kommen Tabellen, virtuelle Listen, Dock-Layout, Editor und Diff. `gpui` wird nicht zusätzlich eingebunden, um Versionskonflikte zu vermeiden.

- Die `Diff`-Komponente zeigt Git-Patches an und löst Konflikte, ist aber **read-only** und berechnet selbst keine Diffs.
- Der editierbare Diff wird aus zwei `Editor`-Instanzen gebaut (Zeilenmarkierungen, Leerzeilen zum Ausrichten, gekoppeltes Scrollen). Die Bibliothek enthält dafür ein Beispiel. Die Ausrichtung beim Tippen wird verzögert mit der Bibliothek `similar` neu berechnet (ohne Temp-Dateien).
- Der History-Graph (Lane-Berechnung und Zeichnen) ist Eigenbau.

### 4.2 Aufbau

Cargo-Workspace mit diesen Crates:

- `keel-git`: Runner, Parser, Repo-Scan, Operationen. Ohne UI-Abhängigkeit, gegen echte temporäre Repos testbar.
- `keel-dotnet`: Projekt-Scan, Streaming-Prozess, Port-Abfrage für das Server-Modul (8.5), und das Programm `keel-dotnet`, das daraus ein Plugin macht. Ohne UI-Abhängigkeit. Abschnitt 8 beschreibt das Verhalten; die Oberfläche zeichnet jetzt das Plugin über das Protokoll.
- `keel-process`: Prozessgruppe und Baum-Stopp, gemeinsam genutzt von `keel-git` und `keel-dotnet`.
- `keel-app`: GPUI-Oberfläche, Zustand, Einstellungen. Dasselbe Binary dient als Askpass- und Sequence-Editor-Hilfsprogramm (interaktiver Rebase).

- `keel-plugin-protocol`, `keel-plugin-sdk`, `keel-ui-codegen`: Plugin-System (`PLUGINS.md`), alle ohne UI-Abhängigkeit. Plugin-Host und Renderer liegen in `keel-app`.

Persistenz: eine Konfigurationsdatei (TOML) im Plattform-Standardordner für Repoliste, Gruppen, Scan-Ordner und Einstellungen. Keine Datenbank. Der Repo-Zustand wird immer frisch aus Git gelesen.

Aktualisierung: beim Fokussieren des Fensters, nach eigenen Aktionen und manuell. Datei-Watcher und automatisches Hintergrund-Fetch erst, wenn das nicht reicht.

## 5. Nicht-funktionale Ziele

Zielwerte, noch nicht gemessen:

- 50 Repos in der Übersicht: Liste sofort sichtbar, Status füllt sich nach und ist nach wenigen Sekunden vollständig.
- History mit 100.000 Commits: erste Seite unter 1 s, flüssiges Scrollen.
- Destruktive Aktionen (Verwerfen, hard Reset, Branch/Worktree löschen, Force-Push) nur mit Bestätigung, die die Folge benennt.
- Vollständige Tastaturbedienung der Kernabläufe.
- Helles und dunkles Theme. Voreinstellung nach der Systemeinstellung, auch wenn sie sich bei laufender App ändert. In den Einstellungen lässt sich Hell oder Dunkel auch fest wählen.
- UI in Deutsch und Englisch, umschaltbar; Voreinstellung nach Systemsprache. Texte liegen von M0 an in Übersetzungsdateien. Git-Ausgaben werden unverändert angezeigt.
- Verteilung: zunächst nur für den eigenen Gebrauch, später als internes Tool. Code-Signing, Notarisierung und Updates werden erst dann geplant.

## 6. Meilensteine

| # | Inhalt | Fertig, wenn |
| --- | --- | --- |
| M0 | Durchstich: Fenster, Git-Runner, Umgebung, Fetch | Fetch mit bestehender Anmeldung klappt auf macOS **und** Windows |
| M1 | Repo-Scan, Übersicht, Sammel-Fetch/-Pull/-Branchwechsel | der Multi-Repo-Alltag geht ohne Terminal |
| M2 | Status, Stagen, Commit, Push, Diff read-only, Bildvorschau und -vergleich, Hex-Viewer | normaler Commit-Ablauf vollständig |
| M3 | History-Graph, Branches, Tags, Stashes, Reset, Revert, Remote-Verwaltung | |
| M4 | Editierbarer Diff | |
| M5 | Merge, Konflikte, interaktiver Rebase, Cherry-Pick | |
| M6 | Worktrees, Submodule, Blame, Dateihistorie, Clone, Paketierung | lokal installierbare Builds |

### Server-Modul: Arbeitspakete

Werden nacheinander umgesetzt; jedes baut auf den vorherigen auf. Vor P2 muss das .NET SDK (ab 8) installiert sein. P3 braucht eine Windows-Maschine; fehlt sie, rückt P3 ans Ende.

| # | Inhalt | Fertig, wenn |
| --- | --- | --- |
| P1 | Gemeinsame Prozess-Helfer aus `keel-git` nach `keel-process` ziehen (8.5) | Git verhält sich wie vorher, Tests laufen |
| P2 | `keel-dotnet` ohne UI auf macOS: Bauen, Starten, Ausgabe streamen, Farb-Variablen, Ports, Stoppen (8.3) | ein Test betreibt ein Beispielprojekt und lässt keinen Prozess zurück; die App unter `dotnet run` liegt in derselben Prozessgruppe (sonst Kindprozesse über `ps` suchen) |
| P3 | Dasselbe unter Windows: Job-Objekt, Port-Tabelle, sauberes Stoppen prüfen | der Test aus P2 läuft auf echtem Windows |
| P4 | Projekt-Scan, Auswahlliste, Konfiguration, Abschnitt in der Seitenleiste (8.2, 8.4.1) | die Projekte eines Ordners erscheinen und bleiben nach Neustart |
| P5 | Server-Tab: Start, Stopp, Neustart, farbige Konsole (Autoscroll, Kopieren, Leeren), Ports, Nachfrage beim Beenden | ein Projekt lässt sich ohne Terminal betreiben |
| P6 | Gruppen als Raster, alle starten/stoppen, nacheinander bauen (8.4.3) | mehrere Konsolen laufen in einem Tab |
| P7 | Übersicht mit Umschalter Git / Server, Kennzahlen, Mehrfachaktionen (8.4.2) | alle Server lassen sich aus der Übersicht steuern |
| P8 | Bezug zu Repos, Hinweise bei Git-Sammelaktionen, Suchen/Filtern in der Konsole | Kapitel 8 ist vollständig umgesetzt |

## 7. Risiken

| Risiko | Gegenmaßnahme |
| --- | --- |
| GPUI und `gpui-kit` ändern sich schnell; `gpui-kit` 1.0.0 ist wenige Tage alt | exakt pinnen, in M0 auf beiden Plattformen bauen |
| Windows-Verhalten (Askpass, SSH-Variante, Konsolenfenster, lange Pfade, CRLF) ist ungeprüft | M0 auf echtem Windows |
| Editierbarer Diff ist der größte Eigenbau am Editor | früh prototypisieren, notfalls zuerst ein Editor mit Änderungsmarken |
| Login-Shell-Umgebung lässt sich nicht lesen | Fallback auf Prozessumgebung, Warnung, einstellbare Pfade |
| Kein .NET SDK auf dem aktuellen Entwicklungsrechner; das in Kapitel 8 beschriebene Verhalten von `dotnet` ist ungeprüft | SDK installieren, P2 zuerst |
| Windows: nur hartes Stoppen | `AttachConsole` + `GenerateConsoleCtrlEvent` auf echtem Windows erproben |
| Die Port-Abfrage liefert auf manchen Systemen nichts oder ist langsam | nach 30 s gilt der Server als „Läuft“ ohne Portangabe (8.3.1) |
| Farbcodes erscheinen trotz Variablen nicht (eigener Logger wie Serilog; unter Windows ohne Konsole möglich) | Ausgabe bleibt lesbar, nur ohne Farbe |
| Sehr viel Ausgabe in vielen Kacheln | Ringpuffer, Bündelung, virtualisiertes Rendern; mit einem Lasttest messen |

Build-Voraussetzungen: aktuelles stabiles Rust; macOS mit Xcode, Windows mit MSVC Build Tools.

## 8. Server-Modul

### 8.1 Ziel und Umfang

Keel startet ASP.NET-Projekte, zeigt ihre Konsolenausgabe und ihre tatsächlichen Ports und stoppt sie wieder. C#-Projekte werden aus einem Ordner automatisch gefunden. Mehrere Konsolen lassen sich in einem Tab als Raster zeigen.

#### Nicht-Ziele (erste Version)

- Kein Debugger, kein Build-System, keine NuGet-Verwaltung.
- Keine Eingabe in die Konsole (kein PTY, `stdin` geschlossen).
- Kein `dotnet watch`/Hot Reload (später).
- Kein Autostart beim App-Start, kein automatischer Neustart nach Absturz.
- Keine .NET-Aspire-Integration, kein Docker, kein IIS Express.
- Keine anderen Sprachen (Node usw.). Das Server-Modul bekommt keine eigene Abstraktion dafür; das Plugin-System (`PLUGINS.md`) ist davon unabhängig.
- Keine CPU- und Speicherwerte (später, siehe 8.6).

### 8.2 Projekte finden

- Eingabe: ein Ordner (Auswahldialog oder Drag & Drop in die Server-Übersicht).
- Gesucht werden `*.csproj` mit derselben Traversierung wie beim Repo-Scan (Tiefe 5, keine Symlinks, versteckte Ordner aus). Zusätzlich zu den bisherigen Ausnahmen werden `bin` und `obj` übersprungen.
- Ergebnis ist eine Auswahlliste wie beim Repo-Scan mit **allen** gefundenen `.csproj`, standardmäßig alle angehakt. Der Nutzer wählt ab, was er nicht braucht. Keel bewertet nicht, ob ein Projekt startbar ist; eine Bibliothek schlägt beim Start mit der Meldung von `dotnet` fehl.
- Der Scan **liest nur Dateien**. Er ruft weder `dotnet` noch MSBuild auf.
- Gefundene Ordner werden gemerkt und lassen sich erneut scannen. Entfernen löscht keine Dateien.

**Bezug zu Repos:** Liegt ein Projekt in einem bekannten Repo (nächster übergeordneter Ordner), zeigt Keel dessen Branch und Änderungsstand beim Server an und verlinkt das Repo. Ein Repo ist keine Voraussetzung.

### 8.3 Starten, Beobachten, Stoppen

#### 8.3.1 Ablauf

1. **Bauen:** `dotnet build <csproj>`
2. **Starten:** `dotnet run --project <csproj> --no-build`

Startprofile liest Keel nicht. `dotnet run` wendet `launchSettings.json` selbst wie im Terminal an.

Der getrennte Bauschritt liefert den Zustand „baut“ ohne Textanalyse. MSBuild- und Compiler-Dienste können den Bau überleben und die Ausgabe offen halten; deshalb endet der Bauschritt wie in `process.rs` mit dem Ende des Prozesses, nicht mit dem Ende der Ausgabe. `MSBUILDTERMINALLOGGER=off` verhindert die live neu zeichnende Ausgabe neuerer SDKs. Werden mehrere Server zusammen gestartet, wird **nacheinander gebaut**, damit gemeinsam genutzte Bibliotheken nicht gleichzeitig geschrieben werden. Das Starten läuft danach parallel.

Beide Schritte laufen mit der Login-Shell-Umgebung aus 3.2.

**Mindestversion:** .NET SDK 8 (Vorschlag). Keel prüft das beim ersten Zugriff auf das Server-Modul; ohne SDK bleibt der Git-Teil voll nutzbar.

| Zustand | Bedeutung |
| --- | --- |
| Gestoppt | kein Prozess |
| Wartet | steht in der Bau-Warteschlange |
| Baut | `dotnet build` läuft |
| Startet | Prozess läuft seit höchstens 30 s, noch kein Port offen |
| Läuft | mindestens ein Port offen, oder der Prozess läuft seit 30 s ohne Port (z. B. Hintergrunddienste) |
| Stoppt | Stop angefordert, Prozess noch nicht beendet |
| Fehlgeschlagen | Bau oder Prozess endete mit Fehler (Exit-Code wird gezeigt) |

#### 8.3.2 Ports

Maßgeblich ist das **Betriebssystem**, nicht die Ausgabe: Welche TCP-Ports hört die Prozessgruppe des Servers ab? Damit bleibt die Regel aus 3.1 (keine Meldungstexte parsen), und es funktioniert auch bei abgeschaltetem Logging.

| Plattform | Abfrage |
| --- | --- |
| macOS | `lsof -nP -a -g <pgid> -iTCP -sTCP:LISTEN -Fn` |
| Windows | `GetExtendedTcpTable` (IPv4 und IPv6, aus `windows-sys`), gefiltert auf die PIDs im Job-Objekt des Servers; keine Textausgabe, die übersetzt sein könnte |

- Abgefragt wird im Sekundentakt beim Start, danach alle 5 s, eine Abfrage für alle Server.
- Jeder Port ist anklickbar und öffnet den Browser. Das Schema (`http`/`https`) kommt aus einer URL mit diesem Port in der Konsolenausgabe, sonst `http`.

#### 8.3.3 Konsole

- `stdout` und `stderr` werden zeilenweise gestreamt, Build und Lauf in derselben Konsole mit Trennzeile.
- Farben: `DOTNET_SYSTEM_CONSOLE_ALLOW_ANSI_COLOR_REDIRECTION=1` und `Logging__Console__FormatterOptions__ColorBehavior=Enabled`. Ausgewertet werden nur SGR-Farbcodes (16 Farben, fett), alle anderen Steuerfolgen werden entfernt. 256-Farben und Truecolor werden ohne Farbe gezeigt.
- Ringpuffer von 10.000 Zeilen je Server, virtualisiert gerendert. Überlange Zeilen werden gekürzt.
- Autoscroll, solange die Ansicht am Ende steht; hochscrollen hält sie fest.
- Suchen/Filtern, Kopieren, Leeren.
- Die Ausgabe wird **nicht gespeichert** (kann Geheimnisse enthalten). Nach einem Absturz bleibt sie bis zum nächsten Start sichtbar.

#### 8.3.4 Stoppen und Lebenszyklus

- **macOS:** SIGTERM an die Prozessgruppe, nach 10 s SIGKILL. Stoppen blockiert die UI nie.
- **Windows:** Die Prozesse laufen in einem Job-Objekt (`JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`), das beim Stoppen beendet wird. Der Prozess wird unmittelbar nach dem Start zugeordnet. Ein Kindprozess, den er in diesem kurzen Moment schon gestartet hätte, entkäme dem Job; falls das je auftritt, muss angehalten gestartet werden. Das ist ein **hartes** Ende, ASP.NET-Shutdown-Hooks laufen nicht. Sauberes Herunterfahren ist nicht umgesetzt: `GenerateConsoleCtrlEvent` erreicht nur Prozesse an der eigenen Konsole, Keel müsste sich dafür vorübergehend an die versteckte Konsole des Servers hängen (`AttachConsole`, wirkt auf den ganzen Prozess). Das wird erst mit einer Windows-Maschine erprobt.
- Neustart = Stoppen, Bauen, Starten.
- Je Projekt läuft höchstens eine Instanz.
- Server gehören zur App, nicht zum Tab: Tab schließen stoppt nichts.
- Beim Beenden der App mit laufenden Servern: Nachfrage, dann alle stoppen. Sie laufen nicht unbeaufsichtigt weiter.
- Stürzt die App ab, beendet Windows die Server über das Job-Objekt. Unter macOS können sie weiterlaufen; ein belegter Port zeigt sich beim nächsten Start in der Fehlermeldung von `dotnet`.

### 8.4 Oberfläche

#### 8.4.1 Seitenleiste

Eigener, einklappbarer Abschnitt **Server** unter den Repositories, mit Anzahl. Je Eintrag: Name, Statuspunkt, erster Port. Start/Stopp-Knopf beim Überfahren und per Tastatur. Darunter die gespeicherten Gruppen.

#### 8.4.2 Übersicht (überarbeitet)

Eine Seite „Übersicht“ mit Umschalter **Git | Server**. Der zuletzt gewählte Bereich wird gemerkt. Am Umschalter steht je eine Kurzzahl, z. B. „Git · 3 geändert“ und „Server · 2 laufen“, damit man sieht, was im anderen Bereich los ist.

- **Git:** die heutige Tabelle, unverändert.
- **Server:** oben Kennzahlen (laufend, baut, fehlgeschlagen), darunter eine Tabelle:

| Spalte | Inhalt |
| --- | --- |
| Name | Projekt |
| Status | Zustand aus 8.3.1 |
| Ports | anklickbar |
| Laufzeit | seit dem Start |
| Fehler / Warnungen | gezählt nach Entfernen der Farbcodes an den Präfixen `fail:`/`crit:`/`warn:` und MSBuild `: error`/`: warning`; nur ein Hinweis, kein verlässlicher Wert |
| Repo | Branch und Änderungen, Sprung zum Repo |

Mehrfachauswahl mit **Starten, Stoppen, Neustarten, Als Gruppe öffnen**.

#### 8.4.3 Konsolen-Tab und Gruppen

- Klick auf einen Server öffnet seinen Tab: Kopfzeile (Status, Ports, Start/Stopp/Neustart, Leeren), darunter die Konsole.
- Eine **Gruppe** ist eine benannte, gespeicherte Liste von Servern und öffnet als **ein** Tab mit Raster.
- Anlegen: in der Server-Übersicht mehrere auswählen → „Als Gruppe öffnen“. Im Gruppen-Tab: hinzufügen, entfernen, umbenennen, löschen. Ziehen von Tabs aufeinander kommt nicht in die erste Version.
- Layout automatisch: Spalten = ⌈√n⌉, Zeilen = ⌈n / Spalten⌉; die letzte Zeile füllt die Breite. Also 2 → nebeneinander, 3 → 2 + 1, 4 → 2 × 2, 5 → 3 + 2, 9 → 3 × 3.
- Ab 10 Servern bleibt das Raster bei 3 Spalten und scrollt.
- Jede Kachel hat eine eigene kleine Kopfzeile und lässt sich vorübergehend maximieren.
- Kopfzeile der Gruppe: alle starten, alle stoppen.
- Keine frei verschiebbaren oder ziehbaren Kacheln. Das Grid- und Dock-Layout von `gpui-kit` wird dafür nicht gebraucht.
- Ein Server darf in mehreren Gruppen sein und zugleich einen eigenen Tab haben; alle zeigen denselben Puffer.

#### 8.4.4 Zusammenspiel mit Git

Läuft ein Server eines Repos und ein Sammel-Branchwechsel oder -Pull betrifft es, weist die Bestätigung darauf hin („2 Server laufen aus diesem Repo“). Keel stoppt nichts von sich aus.

### 8.5 Technik

- **Neue Crate `keel-dotnet`** (ohne UI): Projekt-Scan, Streaming-Prozess, Port-Abfrage. Sie ist wie `keel-git` eigenständig testbar.
- Der vorhandene Runner (`keel-git/src/process.rs`) eignet sich nicht: Er sammelt die Ausgabe bis zum Ende und hat ein Timeout. Neu ist ein Streaming-Start ohne Timeout; Prozessgruppe, `CREATE_NO_WINDOW` und Baum-Stopp werden gemeinsam genutzt (in eine kleine Crate `keel-process` ziehen).
- Windows braucht für Job-Objekte `windows-sys`.
- Weder `.csproj` noch `launchSettings.json` werden ausgewertet.
- Ausgabe wird gebündelt an die UI gegeben (höchstens alle 50 ms), damit viel Logging sie nicht blockiert.
- Konfiguration: Server (Pfad, Scan-Ordner), Gruppen, `servers_collapsed`, Bereich der Übersicht; Pfad zu `dotnet` einstellbar. Neue Tab-Arten `Server` und `Group`; `restore_tabs` verwirft Tabs verschwundener Projekte. Alte Konfigurationen bleiben lesbar.
- Texte in Deutsch und Englisch wie bisher.

#### Vertrauen

Bauen und Starten **führt Code aus dem Projekt aus** (MSBuild-Targets, Analyzer, das Programm selbst). Das passiert nur auf ausdrücklichen Klick, nie beim Scan. Die Auswahlliste ist die Stelle, um fremde Projekte abzuwählen.

### 8.6 Entschiedene Fragen

| Frage | Entscheidung | Verworfen, weil |
| --- | --- | --- |
| Repos und Server zusammenlegen? | Getrennte Abschnitte in der Seitenleiste, eine Übersicht mit Umschalter, Verknüpfung über den Ordner | eine gemeinsame Liste passt nicht: ein Repo hat oft mehrere oder keine Server |
| Welche Projekte? | alle `.csproj`, der Nutzer wählt | eine Erkennung startbarer Projekte ist unnötige Sonderlogik |
| Port woher? | vom Betriebssystem | Logzeile ist abschaltbar, die konfigurierte URL ist nur die Absicht |
| Gruppen: temporär oder gespeichert? | gespeichert, mit Namen | man startet meist dieselbe Kombination |
| Server beim Beenden? | nach Nachfrage stoppen | verwaiste Prozesse belegen Ports |
| Konsole als Terminal? | nein, nur Ausgabe | PTY bringt Abhängigkeit und Aufwand ohne Bedarf |
| CPU/RAM? | später | braucht Zusatzabfragen oder neue Abhängigkeit |
| Start mehrerer Server | nacheinander bauen, parallel laufen | paralleles Bauen kollidiert bei gemeinsamen Bibliotheken |
