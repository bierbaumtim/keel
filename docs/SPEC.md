# Keel – Spezifikation (Entwurf)

Stand: 18.12.2026 · „Keel“ ist der Arbeitstitel (Name des Repos).

## 1. Vision und Umfang

Keel ist eine zentrale Desktop-App für Entwickler. Das erste Modul ist ein vollwertiger Git-Client. Sein Schwerpunkt ist die Arbeit mit **vielen Repositories gleichzeitig**.

### Harte Vorgaben

| Vorgabe | Festlegung |
| --- | --- |
| Sprache / UI | Rust und GPUI |
| Git-Anbindung | ausschließlich die installierte `git`-CLI |
| Zugangsdaten | vorhandene Anmeldungen werden genutzt, die App speichert nichts; nur eine SSH-Passphrase wird bei Bedarf durchgereicht (3.2) |
| Plattformen | macOS und Windows |

### Nicht-Ziele (erste Version)

- Kein Linux-Build (nicht angefragt, wird aber auch nicht aktiv verbaut).
- Keine Hosting-Integration (Pull Requests, Issues, CI).
- Keine eigene Zugangsdatenverwaltung, kein eigener SSH-Client.
- Keine IDE: Editiert wird nur im Kontext von Git (Diff, Konflikt, Working Tree).
- Kein Plugin-System. Weitere Dev-Module kommen später und werden dann entworfen.

## 2. Funktionale Anforderungen

### 2.0 Fensteraufbau

- Links eine Seitenleiste: Seiten wie Übersicht und Einstellungen, darunter ein Abschnitt mit den einzelnen Repos, je mit Kurzstatus dahinter (Konflikt/laufende Operation, ahead/behind, Zahl der Änderungen).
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

Eine Tabelle mit allen Repos:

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
- Kein automatisches Stash. Repos mit lokalen Änderungen werden bei Pull und Branchwechsel übersprungen. Ein Stash erfolgt nur auf ausdrückliche Wahl.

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

Die App liest und speichert **keine** Zugangsdaten; einzige Berührung ist das Durchreichen einer SSH-Passphrase. Sie startet `git` so, dass Credential Helper, SSH-Konfiguration, SSH-Agent und Signierschlüssel wie im Terminal wirken.

- **Umgebung:** Eine aus dem Finder gestartete macOS-App erbt die Shell-Umgebung nicht. Beim Start wird deshalb die Umgebung einer interaktiven Login-Shell eingelesen (`$SHELL -i -l -c`, Ausgabe von `env -0` zwischen eindeutigen Markern, Timeout von wenigen Sekunden), damit auch Exporte aus `~/.zshrc` gelten (`PATH`, `SSH_AUTH_SOCK`, …). Sonst fehlen z. B. `gh auth git-credential`, git-lfs oder ein alternativer SSH-Agent.
- **Windows:** Git for Windows mit Git Credential Manager wird genutzt, wie es konfiguriert ist.
- **Nicht überschreiben:** `GIT_SSH`, `GIT_SSH_COMMAND`, `credential.helper` und `core.sshCommand` bleiben unangetastet.
- **Nie unsichtbar hängen:** `GIT_TERMINAL_PROMPT=0`, dazu `SSH_ASKPASS`/`GIT_ASKPASS` auf ein Hilfsprogramm der App (`SSH_ASKPASS_REQUIRE=force`), das jede Rückfrage an die App meldet. Ein eigenes Askpass-Programm des Nutzers bleibt in Kraft: `GIT_ASKPASS` überschreibt `core.askPass`, deshalb setzt die App die Variable nicht, wenn eines von beiden konfiguriert ist (ebenso bei `SSH_ASKPASS`). Dann greift nur das Timeout.
- **SSH-Passphrase durchreichen:** Die App zeigt einen Dialog mit Repo und Key und gibt die Eingabe über das Hilfsprogramm an SSH weiter. Nichts wird gespeichert, zwischengespeichert oder protokolliert. Solange der Dialog offen ist, ruht das Timeout.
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

Cargo-Workspace mit zwei Crates:

- `keel-git`: Runner, Parser, Repo-Scan, Operationen. Ohne UI-Abhängigkeit, gegen echte temporäre Repos testbar.
- `keel-app`: GPUI-Oberfläche, Zustand, Einstellungen. Dasselbe Binary dient als Askpass- und Sequence-Editor-Hilfsprogramm (interaktiver Rebase).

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

## 7. Risiken

| Risiko | Gegenmaßnahme |
| --- | --- |
| GPUI und `gpui-kit` ändern sich schnell; `gpui-kit` 1.0.0 ist wenige Tage alt | exakt pinnen, in M0 auf beiden Plattformen bauen |
| Windows-Verhalten (Askpass, SSH-Variante, Konsolenfenster, lange Pfade, CRLF) ist ungeprüft | M0 auf echtem Windows |
| Editierbarer Diff ist der größte Eigenbau am Editor | früh prototypisieren, notfalls zuerst ein Editor mit Änderungsmarken |
| Login-Shell-Umgebung lässt sich nicht lesen | Fallback auf Prozessumgebung, Warnung, einstellbare Pfade |

Build-Voraussetzungen: aktuelles stabiles Rust; macOS mit Xcode, Windows mit MSVC Build Tools.
