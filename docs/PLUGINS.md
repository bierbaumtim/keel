# Keel – Plugin-System

Stand: 2026-12-20. Umgesetzt; Abweichungen und Offenes stehen in Abschnitt 9. Ein lauffähiges Beispiel ist `crates/keel-plugin-sdk/examples/demo.rs`.

## 1. Ziel

- Keel kann Open Source sein, während interne Funktionen mit internem Wissen und Geheimnissen privat bleiben.
- Änderungen an internen Funktionen erfordern **keinen Neubau von Keel**. Plugins werden zur Laufzeit geladen.
- Plugins liefern eigene Logik, eigene Oberfläche und Einträge in Sidebar, Command Center und Menüs.
- Plugins werden in Rust geschrieben. Die Oberfläche ist in Rust definiert und soll sich an `gpui-component` anlehnen.
- Git bleibt fest eingebaut: Ein Auslagern würde das Protokoll zwingen, die gesamte Oberfläche abzubilden. Das .NET-Server-Modul ist seit 2026-12-21 ein Plugin (Abschnitt 10).

## 2. Architektur

Ein Plugin ist ein **eigener Prozess**. Keel und Plugin tauschen JSON-Nachrichten über stdin/stdout aus, **eine Nachricht je Zeile**. Logs eines Plugins gehen nach stderr. Innerhalb jedes Prozesses reicht ein Lese-Thread die Nachrichten über einen Channel weiter (`keel-app`: `async-channel`, SDK: `std::sync::mpsc`). Eine Zeile ist höchstens 8 MiB lang.

```
Plugin (privates Repo)                  Keel (öffentliches Repo)
  Zustand + view()  ──── UI-Baum ────▶  Renderer → gpui-component
  update(Msg)       ◀─── Ereignisse ──  Klick, Eingabe, Auswahl
```

| Crate | Inhalt | GPUI |
|---|---|---|
| `keel-plugin-protocol` | Nachrichten, Knotentypen, Komponentenliste, Protokollversion | nein |
| `keel-plugin-sdk` | Builder und Ereignisschleife für Plugins | nein |
| `keel-ui-codegen` | Generator für die Komponentenliste | nein |
| `keel-app` | Plugin-Host und Renderer | ja |

Nur `keel-app` hängt weiterhin von UI-Crates ab. Das private Repo hängt vom SDK ab.

### Start und Lebenszyklus

- Keel startet nur Programme, die der Nutzer selbst in den Einstellungen eingetragen hat. **Nie** etwas, das in einem gescannten Repository liegt.
- Prozessbäume verwaltet `keel-process`.
- Ein Plugin, das hängt, abstürzt oder ungültige Nachrichten sendet, darf Keel weder blockieren noch beenden. Keel zeigt den Fehler und bietet einen Neustart an. Ein Test zeichnet dazu jede Komponente mit extremen Werten; Anzahlen begrenzt Keel auf 10.000. Beliebige Kombinationen sind damit nicht geprüft.
- Ein Plugin läuft mit allen Rechten des Nutzers. Es gibt keine Sandbox.

## 3. Handshake und Kompatibilität

Die Protokollversion ist unabhängig von der Version von `gpui-kit`. Keel beginnt, das Plugin meldet mit `register`, was es hat, und Keel übergibt die gespeicherten Daten. Meldet sich ein Plugin nicht binnen 10 Sekunden, wird es beendet.

```json
{"type":"hello","protocol":"0.2","language":"de"}
{"type":"register","protocol":"0.2","name":"Demo","version":"1.0.0","sections":[{"id":"net","title":"Server","collapsible":true}],"pages":[{"id":"notes","title":"Notes"}],"overview":[],"settings":[],"commands":[]}
{"type":"ready","data":null}
{"type":"update","sections":{"net":{"entries":[{"id":"s:api","title":"Api","tone":"good","detail":":5000"}]}}}
```

`register` beschreibt nur das Gerüst: Abschnitte der Seitenleiste, feste Seiten, Seiten der Übersicht, Einstellungsfelder und Befehle, die es immer gibt. Es gilt **einmal**; weitere werden ignoriert, ebenso alles davor. Die einzige Ausnahme: Nach `language` sendet das Plugin `register` und den Inhalt erneut.

Was sich ändert, kommt mit `update`: je Abschnitt seine Einträge und ob er eingeklappt ist, Markierungen fester Seiten (`marks`), Werte der Einstellungen und vom Inhalt abhängige Befehle. Ein Schlüssel ersetzt den bisherigen Stand dieses Schlüssels, fehlende bleiben. Keel übernimmt höchstens alle 100 ms, der neueste Stand gewinnt. Ein nicht angemeldeter Abschnitt wird abgelehnt (`rejected`).

| Fall | Verhalten |
|---|---|
| Hauptversion 0: gleiche Nebenversion | funktioniert |
| Hauptversion 0: andere Nebenversion | Plugin wird nicht geladen, Keel nennt den Grund |
| Ab 1.0: Plugin älter, gleiche Hauptversion | funktioniert |
| Ab 1.0: Plugin neuer, gleiche Hauptversion | unbekannte Eigenschaften und Nachrichten werden ignoriert, unbekannte Komponenten als Platzhalter gezeigt |
| Ab 1.0: andere Hauptversion | Plugin wird nicht geladen |

Regeln:

1. Ab 1.0 kommen innerhalb einer Hauptversion nur optionale Felder hinzu. Unbekannte Werte haben einen Rückfallwert.
2. Der Generator vergleicht sein Ergebnis mit dem eingecheckten Stand und bricht ab, wenn eine Eigenschaft fehlt oder ihren Typ ändert.
3. Dann wird entschieden: die alte Eigenschaft in Keel auf die neue Methode abbilden, oder die Version erhöhen.
4. Tests spielen gespeicherte Nachrichten veröffentlichter, noch unterstützter Versionen gegen das aktuelle Keel ab und prüfen, dass es jede genannte Komponente und Eigenschaft noch gibt.

### Ablehnungen im SDK

`Plugin::rejected(what, reason, cx)` bekommt jede Ablehnung, z. B. um sie zu protokollieren. Ohne eigene Methode schreibt das SDK sie nach stderr, das Keel nur zeigt, wenn das Plugin endet.

### Listen und Bäume

Von `items` (auch je Ebene eines Baums) zeigt Keel höchstens 10.000 und meldet mit `rejected`, wenn es kürzt. Kommen neue `items`, bleiben die Auswahl und die geöffneten Ordner erhalten: Keel erkennt sie am `key`. Ändert das Plugin selbst `expanded` eines Ordners, gilt das.

### Seitenleiste

Von jedem Plugin zeigt die Seitenleiste höchstens 25 Seiten: erst die festen `pages`, dann die Einträge der Abschnitte. Ein gefalteter Abschnitt verbraucht davon nichts, und die Überschriften bleiben. Die übrigen gibt es weiterhin; das Plugin führt sie auf einer eigenen Seite oder im Overview auf und öffnet sie mit `open_page`.

### Lange Texte

Von einem Titel, einer Detailzeile (Aufgaben, Seitenleiste, Übersicht) oder einem Hinweis (`notify`) zeigt Keel die ersten 1.000 Zeichen und meldet das mit `rejected`. Eine Aufgabe mit längerer `id` lehnt es ab.

### Geheimnisse

Ein Plugin fragt mit `secret { request, op, key, value }` (`get`, `set`, `delete`; im SDK `Context::secret_get`, `secret_set`, `secret_delete`) und bekommt genau eine Antwort `secret_result`. Mehrere auf einmal liest `secret { request, op: "get_many", keys }` (`Context::secret_get_many`, höchstens 100 Schlüssel); die Antwort nennt in `values` die gefundenen. Was angefragt ist, führt Keel auch dann zu Ende, wenn das Plugin gestoppt oder Keel beendet wird. Keel legt unter einer zufälligen ID je Plugin ab, die nur Keel kennt: Ein Plugin kann die Einträge eines anderen nicht benennen. Ein Schlüssel hat 1 bis 128 Zeichen aus Buchstaben, Ziffern, `-`, `_` und `.`, ein Wert höchstens 2560 Byte in UTF-16, ein Plugin höchstens 100 Einträge.

Beim Entfernen eines Plugins löscht Keel seine Geheimnisse; geht das nicht, bleibt es abgeschaltet in der Liste. Eine neuere Version aus derselben Quelle behält sie, ein anderes Programm mit nur demselben Dateinamen nicht.

**Kein Schutz** vor anderen Programmen desselben Nutzers: Sie können den Schlüsselbund lesen, auch andere Plugins an Keel vorbei, denn es gibt keine Sandbox.

### Datenablage

Alle Daten von Keel liegen an **einem Ort**, auch die der Plugins. Das Protokoll enthält dafür ein Settings-Repository: Ein Plugin lädt und speichert seine Daten über Nachrichten an Keel und legt selbst keine Dateien ab.

- Keel trennt die Daten nach Plugin-ID. Ein Plugin sieht nur seine eigenen.
- Keel speichert die Werte, ohne sie zu deuten.
- Ablage im Konfigurationsordner von Keel, je Plugin eine eigene Datei. Ein fehlerhafter Eintrag beschädigt so nicht die Einstellungen von Keel.
- **Keine Zugangsdaten** über das Repository (siehe Abschnitt 7).

## 4. UI-Protokoll

Das Plugin hat einen Zustand und beschreibt daraus die Oberfläche. Zuerst schickt das SDK den ganzen Baum. Ändert sich der Zustand, vergleicht es den neuen mit dem alten Baum und sendet nach Möglichkeit nur die Änderungen. Dafür braucht jedes Element eine stabile ID.

```rust
v_flex()
    .child(label(&self.status))
    .child(button("deploy").label("Deploy").on_click(Msg::Deploy))
```

### Stand eines Baums

Jede `view` und jeder `patch` trägt eine `version`, die je Oberfläche zählt. Ein Ereignis nennt die Version, in der es geschah; das SDK findet damit den Handler von damals (die letzten 8 Bäume) und trifft so das angeklickte Element, auch wenn die Liste sich inzwischen geändert hat.

Passt ein `patch` nicht zum Baum in Keel, fordert Keel die Seite mit `show` neu an (höchstens einmal pro Sekunde). Wird ein Tab geschlossen, sendet Keel `hide`; bis zum nächsten `show` wird die Seite nicht gezeichnet.

### Werte von Feldern

Ein Feld beginnt mit dem `value` des Baums. Danach hält Keel, was der Nutzer eingibt; ein neues `value` ändert nichts. Das Plugin setzt oder leert ein Feld ausdrücklich mit `set_value { surface, node, value }` (`Context::set_value`); `surface` ist die Seite, die Übersichtsseite oder `dialog`. Nur dort ändert sich das Feld.

### Lange Arbeit

`task { id, title, detail, progress, cancellable }` trägt eine Arbeit in Keels Liste ein; dieselbe ID aktualisiert sie, `task_done` nimmt sie heraus (`Context::task`, `task_done`). Keel zeigt in der Statuszeile die Zahl der laufenden Aufgaben, ein Klick die Liste; der Knopf einer abbrechbaren sendet `cancel_task` (`Plugin::cancel_task`). Höchstens 10 sind je Plugin offen. Je Plugin zählt eine Fortschrittsmeldung alle 100 ms; das SDK taktet selbst, der letzte Stand kommt immer an, Beginn und Ende gehen sofort durch. Endet ein Plugin, verschwinden seine Aufgaben.

### Sprache und Ablehnungen

Ändert der Nutzer Keels Sprache, sendet Keel `language`; das SDK ruft `Plugin::language` auf und meldet alles erneut. Tut Keel etwas nicht, was das Plugin verlangt, sendet es `rejected { what, reason }` (englisch, für Autoren; das SDK schreibt es nach stderr): `open_url`, `copy`, `open_page`, `open_repo`, `update` und `style`.

### Makro

Die Komponentenliste steht einmal im Protokoll-Crate (`components.rs`, Makro `for_each_component!`). Daraus entstehen die Builder im SDK (ohne GPUI) und in `keel-app` die Übersetzung nach GPUI. Ein Knoten ist für alle Komponenten gleich aufgebaut: ID, Art, Eigenschaften, Stile, Ereignisse, Kinder.

### Generator

Ein Makro sieht fremde Crates nicht. `keel-ui-codegen` findet den Quelltext von `gpui-component` (Stand des Entwurfs: 1.0.0) über `cargo metadata`, liest ihn mit `syn` und schreibt die Komponentenliste, alle Eigenschaften (`protocol.txt`) und das Ausgelassene (`report.txt`) in eingecheckte Dateien. Fehlt eine stabile Eigenschaft, bricht er ab (`--accept-breaking` schreibt trotzdem).

```bash
cargo run -p keel-ui-codegen
```

Er läuft von Hand nach einem Update von `gpui-kit`, nicht in `build.rs`, damit jede Änderung im Diff sichtbar ist.

- Er nimmt **alle** Komponenten. Ausnahmen stehen in einer Liste.
- Er meldet, was er ausgelassen hat und warum.
- Komponenten sind als **stabil** (Kompatibilitätszusage) oder **experimentell** markiert. Stabil sind derzeit nur `button` und `checkbox`.

| Gefunden | Ergebnis |
|---|---|
| `label(mut self, impl Into<SharedString>)` | Text-Eigenschaft |
| `loading(mut self, bool)` | Bool-Eigenschaft |
| `compact(mut self)` | Flag |
| `track_focus(mut self, &FocusHandle)` | ausgelassen, nicht als JSON darstellbar |

Regeln für Traits:

| Trait | Im Code | Im Protokoll |
|---|---|---|
| `Disableable` | `.disabled(true)` | `"disabled": true` |
| `Selectable` | `.selected(true)` | `"selected": true` |
| `Sizable` | `.xsmall()`, `.with_size(…)` | `"size": "xsmall"` |
| `ButtonVariants` | `.primary()`, `.danger()` | `"variant": "danger"` |

### Styling und Layout

**Alles**, was `Styled` kann, gehört ins Protokoll, auch die Stile für Hover und Active. Farben werden als **Werte** übertragen, nicht als Theme-Namen. Eigene Farben eines Plugins folgen deshalb nicht dem Wechsel zwischen Hell und Dunkel.

GPUI leitet für `StyleRefinement` bereits `Serialize` und `Deserialize` ab. Das SDK schreibt dieses JSON selbst, um ohne GPUI zu bleiben; ein Test in `keel-app` vergleicht beides. Die Builder decken die gängigen Methoden ab, `style(Pfad, Wert)` erreicht den Rest. Ein unlesbarer Wert entfällt, die übrigen Stile gelten.

### Ereignisse

Das Plugin hängt eine Nachricht an ein Element. Die Nachricht bleibt im Plugin: Keel meldet nur ID, Ereignisname und Wert. Der Generator braucht je Datentyp eine Regel:

| Handler erhält | Gesendet wird |
|---|---|
| `&ClickEvent` | der Ereignisname |
| `&bool`, `&usize`, `&SharedString` | der Wert |
| nichts außer Window und App | der Ereignisname |
| alles andere, auch Handler mit Rückgabewert | ausgelassen und im Bericht genannt |

### Handler mit Rückgabewert `bool`

Bei `on_ok` und `on_cancel` eines Dialogs heißt `true`: schließen. GPUI braucht die Antwort sofort im UI-Thread. Auf das Plugin zu warten, würde Keel einfrieren.

- **OK:** Keel gibt immer `false` zurück, sendet das Ereignis und zeigt einen Spinner. Das Plugin prüft und antwortet mit `close_dialog` oder, wenn der Dialog bleibt, mit `dialog_answered`; beides macht das SDK. Jeder Dialog hat eine ID (`Dialog::new("id", ..)`), die Antworten und Ereignisse einem Dialog zuordnet. `Dialog::busy(true)` zeigt den Spinner weiter.
- **Abbrechen und Escape:** schließen immer sofort in Keel, auch wenn das Plugin hängt.

Andere Handler mit Rückgabewert lässt der Generator aus.

### Von Hand geschriebene Adapter

Tabelle, Eingabefeld, Auswahlliste, Liste und Dialog kann der Generator nicht erzeugen. Sie haben ein Zustandsobjekt, das zwischen den Neuzeichnungen lebt, holen ihre Daten über ein Trait (`TableDelegate`) oder werden per Aufruf geöffnet. Jeder Adapter wird **einmal in Keel** geschrieben, nicht je Plugin.

## 5. Grenzen

| Fall | Lösung |
|---|---|
| Aussehen beim Hover | als Stil beschrieben, Keel wendet ihn an |
| Reaktion auf Hover | Ereignis, Antwort kommt verzögert |
| Tippen in ein Feld | Keel hält den Text und meldet Änderungen |
| Code beim Zeichnen (Tabellenzellen, eigene Tooltips) | Inhalt wird vorab mitgeschickt |
| Sehr lange Listen | später: Keel fragt nur die sichtbaren Zeilen ab |
| Eigenes Zeichnen (`canvas`) | nicht unterstützt |
| Tiefe eines Baums | höchstens 60 Ebenen; sonst zeigt Keel statt der Seite den Grund |
| Größe eines Baums | höchstens 10 000 Elemente; sonst ebenso |

Code-Editor oder Commit-Graph eines Plugins sind damit nicht sinnvoll umsetzbar.

## 6. Anpassungen in Keel

- **Tabs:** `config::Tab` wird gespeichert. Plugins bekommen eine allgemeine Variante (Plugin-ID und Seite). Beim Wiederherstellen entfallen Tabs, deren Plugin fehlt. Eine unbekannte Variante würde sonst das Laden der Einstellungen scheitern lassen, und Keel würde nicht mehr speichern.
- **Sidebar, Seiten, Command Center:** `view/shell.rs` und `view/command.rs` nehmen Einträge von Plugins auf.
- **Einstellungen:** Liste der Plugins (Programm, aktiv).

## 7. Regeln aus dem Projekt

- Ein Plugin startet nur durch eine ausdrückliche Handlung des Nutzers: Er trägt es ein oder aktiviert es.
- Keel speichert Zugangsdaten nur für Plugins und nur im Schlüsselbund des Systems, je Plugin getrennt (Abschnitt „Geheimnisse“). Vorhandene Anmeldungen gehen vor. Das ist die einzige Ausnahme von der Ablage an einem Ort. Passwortfelder sind maskiert, ihr Inhalt wird nie protokolliert.
- Texte aus Plugins stehen nicht in `app.yml`. Keels eigene neue Texte (Platzhalter, Ablehnungsgrund) stehen dort mit `en` und `de`.

## 8. Phasen

| Phase | Inhalt | Fertig, wenn |
|---|---|---|
| 1 | Protokoll, Prozess-Host, Handshake, Versionsprüfung, Datenablage, reine Befehle | ein Plugin-Befehl erscheint im Command Center und zeigt seine Ausgabe |
| 2 | Makro, erste zustandslose Komponenten, Ereignisse, Plugin-Seiten | ein Plugin zeigt eine Seite mit Knöpfen |
| 3 | Adapter für Tabelle, Eingabe, Auswahl, Dialog | ein Plugin kann Daten in Tabellen zeigen, in Dialogen erfassen und speichern |
| 4 | Generator, Kompatibilitätstests | alle Komponenten erzeugt oder begründet ausgelassen |

## 9. Stand der Umsetzung

Protokollversion 0.2. 0.1 war die erste veröffentlichte; Plugins dafür müssen neu gebaut werden. Vor der Veröffentlichung hießen die Stände 1.0 bis 1.2.

### Menüs, Tasten, Ziehen

| Funktion | Plugin | Verhalten in Keel |
|---|---|---|
| Menüleiste | ergibt sich aus Seiten, Einträgen und Befehlen | Menü „Plugins“ mit einem Untermenü je Plugin; unter Windows in der Titelleiste |
| Tastenkürzel | `Command::new(..).shortcut("secondary-shift-u")` | gilt in Keels Fenster; braucht Cmd oder Strg; was Keel oder ein Eingabefeld schon belegt, wird nicht vergeben und beim Anmelden gemeldet |
| Kontextmenü | `.menu(Einträge, Msg)` an Box, Text, Tabelle | bei Tabellen mit dem Schlüssel der Zeile |
| Ziehen und Ablegen | `.draggable(Schlüssel)`, `.on_drop(Msg)` | nur innerhalb desselben Plugins |
| Dateien von außen | `.on_drop_files(Msg)` | Keel fügt sie dann nicht als Repository hinzu |
| Tasten an einer Box | `.on_key(Msg)` | solange die Box den Fokus hat |

### Seitenleiste: Abschnitte falten

Ein Abschnitt mit `collapsible` hat in Keel einen Pfeil am Kopf. Ein Klick sendet `section { section, collapsed }`; das Plugin merkt sich den Zustand (`Plugin::section`) und meldet ihn in `Plugin::content`. Abschnitte gehören je einem Plugin.

### Übersicht: Seiten eines Plugins

`Plugin::overview()` (im `register` das Feld `overview`) liefert Seiten, die Keel neben Git im Umschalter der Übersicht zeigt. `title` ist die Beschriftung; eine kurze Zahl dahinter kommt als `marks` mit `update`. Gezeichnet wird wie eine Seite (`show`, `view(id)`, Ereignisse); die ID darf keine ID einer Seite sein, sonst verwirft Keel den Eintrag. Ohne laufendes Plugin zeigt die Übersicht Git; die Wahl bleibt gespeichert (eine für alle Plugins, `overview_side` in der Konfiguration). Die Einstellung „Plugin im Umschalter der Übersicht nennen“ stellt „Plugin: Titel“ voran; Standard ist nur der Titel.

### Einstellungen eines Plugins

`Plugin::settings()` (im `register` das Feld `settings`) beschreibt Einstellungen als `Field::text`, `number` oder `flag`; die aktuellen Werte stehen in `Plugin::content`. Keel zeigt sie als eigene Seite unter dem Namen des Plugins in den Einstellungen; eine Änderung kommt als `setting { id, value }` (`Plugin::setting`). Das Plugin behält den Wert (`save`). Ein Plugin hat keinen eigenen Einstellungsdialog.

### Leisten und Schachtelung

- `action_bar` ist dieselbe Leiste, die Keels eigene Seiten benutzen, und bricht nie um. Ihre Kinder sind `icon_button`, `checkbox`, `text`, `spacer`, `select` und ein `input` mit `prefix`. Das Suchfeld steht immer am hinteren Rand. Passt nicht alles, verlieren zuerst Knöpfe mit Symbol und Text von hinten ihren Text (er bleibt als Tooltip), dann wird das Feld zum Knopf (ein Klick macht es so breit wie die Leiste und legt alle Aktionen ins Menü), danach wandern Aktionen von hinten in das „…“-Menü. Ein `select` wird dort zum Untermenü mit seinen Optionen (Name: `label`, sonst die `id`).
- `panel().flat(true)` zeichnet kein eigenes Panel, nur den Inhalt. Eine Seite, die Keel schon in einem Panel zeigt (Seite der Übersicht), setzt das, damit Panels nicht ineinander liegen.

### Komponenten

- Erzeugt: alles, was sich aus dem Quelltext ergibt, auch Komponenten mit eigenen Kindtypen (`radio_group`, `tab_bar`, `stepper`, `accordion`, Teile der Tabelle und weitere).
- Von Hand: `panel` (schwebender Container wie `panel(cx)` in Keels Seiten), `action_bar`, `icon_button`, `table`, `input`, `select`, `number_input`, `textarea`, `editor`, `slider`, `color_picker`, `color_select`, `date_picker`, `calendar`, `time_field`, `otp_input`, `combobox`, `list`, `tree`, `diff`, `carousel`, `dropdown_button`, `popover`, `description_list`, `kbd`, `message_scroller`, `questionnaire`.
- Ausgelassen (Gründe in `keel-ui-codegen/report.txt`): `Command` (Befehle gehen in Keels Kommandozentrale), Spracheingabe (braucht das Mikrofon), Zubehör des Editors, `Sheet` und `AlertDialog` (dafür gibt es den Dialog), Teile von Keels Fenster (Titelleiste, Sidebar, Einstellungen) und Zeichenbausteine.

Die von Hand geschriebenen Komponenten gelten als experimentell: Der Generator prüft ihre Eigenschaften nicht.

### Abweichungen vom Entwurf

- Grenzen gegen ein Plugin, das überschwemmt: Gespeicherte Daten werden höchstens einmal pro Sekunde geschrieben (beim Beenden, Entfernen und Neustart sofort), höchstens 5 Hinweise je 10 Sekunden, und ein Plugin, das seine Eingabe nicht liest (1024 Nachrichten warten), wird gestoppt.
- Tastenkürzel, die Keel oder ein Eingabefeld schon belegt, werden bei jeder Anmeldung entfernt und einmal gemeldet.
- Ereignisse tragen ID und Name statt der Nachricht; Zusatztasten und Klickzahl werden nicht übertragen.
- Ein Programm, das erneut hinzugefügt wird, bekommt seine alte ID und damit seine Daten. Entfernen löscht weder Programm noch Daten.

## 10. Das Server-Modul als Plugin

Das Programm `keel-dotnet` (Crate `keel-dotnet`, `src/main.rs`) ersetzt das eingebaute Server-Modul. Dafür kamen hinzu:

| Ergänzung | Zweck |
|---|---|
| `Entry` mit `tone`, `detail`, `action` in einem `Section` | Einträge in der Seitenleiste mit Farbpunkt, Kurztext (Port), Abschnitt und Knopf (Start/Stopp); der Punkt steht auch im Tab |
| `log` mit `spans` (`colored_log`) | farbige Konsole |
| `open_url`, `copy`, `pick_folder` / `folder` | Browser, Zwischenablage, Ordnerauswahl. `open_url` nur `http(s)`, höchstens einmal pro Sekunde |
| `busy { count, paths }` | Das Plugin meldet, was läuft. Keel fragt vor dem Beenden und gibt dem Plugin bis zu 30 Sekunden, und es warnt vor Pull und Wechsel unter einem laufenden Server |
| `Plugin::closed` im SDK | Keel schließt stdin, das Plugin stoppt seine Server und endet. Ein Signal würde sie zurücklassen, denn sie laufen in eigenen Sitzungen |

**Installation.** Das Plugin gehört nicht zu Keels Paketen. Der Nutzer installiert es unter Einstellungen → Plugins aus Git: Adresse dieses Repositorys, ein Tag `plugin/dotnet/vX.X.X` und der Paketname `keel-dotnet`. Ein neuerer Tag ersetzt den vorhandenen Eintrag und behält ID, Daten und Tabs. Das gilt auch für einen Eintrag, dessen gleichnamiges Programm es nicht mehr gibt, etwa das früher mitgelieferte. Tabs `Server` und `Group` aus alten Dateien werden zu Seiten `s:<Projekt>` und `g:<Name>` des Plugins.

**Weggefallen:** die Server-Seite der Übersicht, das Ziehen von Ordnern auf die Server-Übersicht (stattdessen auf die Seite „Server“ des Plugins), Umbenennen in der Seitenleiste (Feld „Eigener Name“ auf der Server-Seite), Port-Klick zeigt im Plugin als Knopf. Die Konsole zeigt die letzten 500 Zeilen; der Filter durchsucht alle gehaltenen.

## 11. Versionen und Releases

| Tag | Inhalt |
|---|---|
| `protocol/vX.X.X` | Protokoll und SDK mit derselben Version; sie beginnt mit der Protokollversion (`VERSION`) |
| `plugin/dotnet/vX.X.X` | das .NET-Plugin |
| `vX.X.X` | Keel |

- Plugins in eigenen Repositorys binden das SDK aus Git über einen `protocol/v…`-Tag ein.
- In diesem Repository bleibt es bei Pfad-Abhängigkeiten. Dafür prüft `scripts/check-release.sh`, dass Keel und das .NET-Plugin nur mit einem veröffentlichten Protokoll erscheinen.
- Der Hinweis auf neuere Versionen vergleicht nur Tags mit demselben Teil vor dem letzten `/`.
- Hat ein Plugin eine `Cargo.lock`, baut Keel genau damit. Ohne sie nimmt Cargo die neuesten passenden Versionen.

## Verworfen

| Variante | Grund |
|---|---|
| Module fest einkompiliert | jede interne Änderung erfordert einen Neubau |
| Dynamische Bibliothek | Rust hat keine stabile ABI, GPUI müsste exakt gleich gebaut sein |
| WebAssembly (wie Zed) | Keel müsste jeden Datei-, Netz- und Prozesszugriff bereitstellen |
| Privater Fork | dauerhaftes Zusammenführen von Hand |

Zed lädt Erweiterungen als WebAssembly zur Laufzeit, sie können aber keine eigene Oberfläche beitragen ([Doku](https://zed.dev/docs/extensions/developing-extensions), [Artikel von Oktober 2024](https://zed.dev/blog/zed-decoded-extensions)).
