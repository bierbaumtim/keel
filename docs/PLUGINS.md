# Keel – Plugin-System (Entwurf)

Stand: 2026-12-20. Entwurf, nichts davon ist umgesetzt. Die Codebeispiele sind Skizzen und nicht kompiliert.

## 1. Ziel

- Keel kann Open Source sein, während interne Funktionen mit internem Wissen und Geheimnissen privat bleiben.
- Änderungen an internen Funktionen erfordern **keinen Neubau von Keel**. Plugins werden zur Laufzeit geladen.
- Plugins liefern eigene Logik, eigene Oberfläche und Einträge in Sidebar, Command Center und Menüs.
- Plugins werden in Rust geschrieben. Die Oberfläche ist in Rust definiert und soll sich an `gpui-component` anlehnen.
- Git und .NET bleiben fest eingebaut. Sie enthalten nichts Privates, und ein Auslagern würde das Protokoll zwingen, ihre gesamte Oberfläche abzubilden.

## 2. Architektur

Ein Plugin ist ein **eigener Prozess**. Keel und Plugin tauschen JSON-Nachrichten über stdin/stdout aus, **eine Nachricht je Zeile**. Logs eines Plugins gehen nach stderr. Innerhalb jedes Prozesses reicht ein Lese-Thread die Nachrichten über einen Channel weiter (`keel-app`: `async-channel`, SDK: `std::sync::mpsc`).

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
- Ein Plugin, das hängt, abstürzt oder ungültige Nachrichten sendet, darf Keel weder blockieren noch beenden. Keel zeigt den Fehler und bietet einen Neustart an.
- Ein Plugin läuft mit allen Rechten des Nutzers. Es gibt keine Sandbox.

## 3. Handshake und Kompatibilität

Die Protokollversion ist unabhängig von der Version von `gpui-kit`.

```json
{"plugin": "mein-plugin", "protocol": "1.3"}
```

Keel antwortet mit seiner Protokollversion und der eingestellten Sprache. Das Plugin meldet, was es beiträgt.

| Fall | Verhalten |
|---|---|
| Plugin älter, gleiche Hauptversion | funktioniert |
| Plugin neuer, gleiche Hauptversion | unbekannte Eigenschaften werden ignoriert, unbekannte Komponenten als Platzhalter gezeigt |
| Andere Hauptversion | Plugin wird nicht geladen, Keel nennt den Grund |

Regeln:

1. Innerhalb einer Hauptversion kommen nur optionale Felder hinzu. Unbekannte Werte haben einen Rückfallwert.
2. Der Generator vergleicht sein Ergebnis mit dem eingecheckten Stand und bricht ab, wenn eine Eigenschaft fehlt oder ihren Typ ändert.
3. Dann wird entschieden: die alte Eigenschaft in Keel auf die neue Methode abbilden, oder die Hauptversion erhöhen.
4. Tests spielen gespeicherte Nachrichten älterer Versionen gegen das aktuelle Keel ab.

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

### Makro

Die Komponentenliste steht einmal im Protokoll-Crate. Daraus entstehen Knotentyp und Builder (ohne GPUI) und in `keel-app` die Übersetzung nach GPUI.

```rust
ui_component! {
    Button => gpui_component::button::Button {
        props:  { label: String, tooltip: String, loading: bool },
        flags:  { outline, compact },
        events: { on_click },
    }
}
```

### Generator

Ein Makro sieht fremde Crates nicht. `keel-ui-codegen` findet den Quelltext von `gpui-component` (Stand des Entwurfs: 1.0.0) über `cargo metadata`, liest ihn mit `syn` und schreibt die `ui_component!`-Blöcke in eine eingecheckte Datei.

```bash
cargo run -p keel-ui-codegen
```

Er läuft von Hand nach einem Update von `gpui-kit`, nicht in `build.rs`, damit jede Änderung im Diff sichtbar ist.

- Er nimmt **alle** Komponenten. Ausnahmen stehen in einer Liste.
- Er meldet, was er ausgelassen hat und warum.
- Komponenten sind als **stabil** (Kompatibilitätszusage) oder **experimentell** markiert.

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

GPUI leitet für `StyleRefinement` bereits `Serialize` und `Deserialize` ab. Der Generator spiegelt diese Typen in das Protokoll-Crate, damit das SDK ohne GPUI bleibt, und prüft sie wie jede Komponente auf Änderungen. Ob ältere JSON-Stände mit fehlenden Feldern gelesen werden, muss ein Test zeigen.

### Ereignisse

Das Plugin hängt eine Nachricht an ein Element. Keel schickt sie zurück, wenn das Ereignis eintritt. Der Generator braucht je Datentyp eine Regel:

| Handler erhält | Gesendet wird |
|---|---|
| `&ClickEvent` | Klick mit Zusatztasten und Klickzahl |
| `&bool`, `&usize`, `&str` | der Wert |
| nichts außer Window und App | der Ereignisname |
| eigener Typ (z. B. `DiffLineRange`) | einmal von Hand festgelegte Felder |

### Handler mit Rückgabewert `bool`

Bei `on_ok` und `on_cancel` eines Dialogs heißt `true`: schließen. GPUI braucht die Antwort sofort im UI-Thread. Auf das Plugin zu warten, würde Keel einfrieren.

- **OK:** Keel gibt immer `false` zurück, sendet das Ereignis und zeigt einen Spinner. Das Plugin prüft und antwortet mit `close_dialog` oder einer Fehlermeldung.
- **Abbrechen und Escape:** schließen immer sofort in Keel, auch wenn das Plugin hängt.

Andere Handler mit `bool` (z. B. Zwischenablage) bekommen beim Aufnehmen der Komponente eine eigene Festlegung.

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

Code-Editor oder Commit-Graph eines Plugins sind damit nicht sinnvoll umsetzbar.

## 6. Anpassungen in Keel

- **Tabs:** `config::Tab` wird gespeichert. Plugins bekommen eine allgemeine Variante (Plugin-ID und Seite). Beim Wiederherstellen entfallen Tabs, deren Plugin fehlt. Eine unbekannte Variante würde sonst das Laden der Einstellungen scheitern lassen, und Keel würde nicht mehr speichern.
- **Sidebar, Seiten, Command Center:** `view/shell.rs` und `view/command.rs` nehmen Einträge von Plugins auf.
- **Einstellungen:** Liste der Plugins (Programm, aktiv).

## 7. Regeln aus dem Projekt

- Ein Plugin startet nur durch eine ausdrückliche Handlung des Nutzers: Er trägt es ein oder aktiviert es.
- Keel speichert keine Zugangsdaten. Braucht ein Plugin Zugangsdaten, nutzt es vorhandene Anmeldungen oder den Schlüsselbund des Systems. Das ist die einzige Ausnahme von der Ablage an einem Ort. Passwortfelder sind maskiert, ihr Inhalt wird nie protokolliert.
- Texte aus Plugins stehen nicht in `app.yml`. Keels eigene neue Texte (Platzhalter, Ablehnungsgrund) stehen dort mit `en` und `de`.

## 8. Phasen (Vorschlag)

| Phase | Inhalt | Fertig, wenn |
|---|---|---|
| 1 | Protokoll, Prozess-Host, Handshake, Versionsprüfung, Datenablage, reine Befehle | ein Plugin-Befehl erscheint im Command Center und zeigt seine Ausgabe |
| 2 | Makro, erste zustandslose Komponenten, Ereignisse, Plugin-Seiten | ein Plugin zeigt eine Seite mit Knöpfen |
| 3 | Adapter für Tabelle, Eingabe, Auswahl, Dialog | ein Plugin kann Daten in Tabellen zeigen, in Dialogen erfassen und speichern |
| 4 | Generator, Kompatibilitätstests | alle Komponenten erzeugt oder begründet ausgelassen |

## Verworfen

| Variante | Grund |
|---|---|
| Module fest einkompiliert | jede interne Änderung erfordert einen Neubau |
| Dynamische Bibliothek | Rust hat keine stabile ABI, GPUI müsste exakt gleich gebaut sein |
| WebAssembly (wie Zed) | Keel müsste jeden Datei-, Netz- und Prozesszugriff bereitstellen |
| Privater Fork | dauerhaftes Zusammenführen von Hand |

Zed lädt Erweiterungen als WebAssembly zur Laufzeit, sie können aber keine eigene Oberfläche beitragen ([Doku](https://zed.dev/docs/extensions/developing-extensions), [Artikel von Oktober 2024](https://zed.dev/blog/zed-decoded-extensions)).
