# jhmod-obs

OBS Studio steuern: Szenen, Quellen, Ton, Aufnahme und der Stream im Blick, für Mensch und KI. Ein Modul auf dem
[JHMOD-SDK](https://github.com/Netdoc64/jhmod-sdk).

**Stand: früh.** Geprüft ist es gegen einen Nachbau von OBS, noch nicht gegen das echte Programm.

| Was | Für Menschen | Für KI und Abläufe |
|---|---|---|
| Sehen, ob gestreamt oder aufgenommen wird | große Anzeige oben | `obs_stand` |
| Szene wechseln | Knopf je Szene | `obs_szenen`, `obs_szene_setzen` |
| Mikrofon und Ton stumm schalten, Lautstärke | Knopf je Eingang (nur stumm) | `obs_quelle_setzen` |
| Quellen zeigen und verbergen | „Quellen in dieser Szene“ | `obs_quelle_setzen` |
| Aufnehmen, Stelle markieren, letzte Sekunden sichern | „Aufnahme“ | `obs_aufnahme`, `obs_marken` |
| Aufnahme mit ihren Marken an den Clipper geben | Knopf unter „Aufnahme“ | `obs_clipper` |
| Stream beenden | Knopf, mit Nachfrage | `obs_stream` |
| Eine Quelle weich bewegen, vergrößern, hüpfen lassen, auch mit Rückkehr an ihren Platz | – | `obs_bewegen` |
| Stream starten | Knopf „Live gehen“ oder „Geh live“ sagen | `obs_stream` bittet darum, ein Mensch bestätigt jedes Mal |

## Einrichten

1. OBS Studio ab Version 28 starten. Unter „Werkzeuge“, „WebSocket-Servereinstellungen“ den Server einschalten.
2. Das Passwort von dort am Host eintragen. Das Modul sieht es nie.
3. Das Modul installieren und ihm am Host erlauben, OBS Studio zu steuern.

Du brauchst einen Host, der die Fähigkeit `leitung_obs` kennt. Ältere Hosts weisen das Paket ab.

## Was es nicht tut

- Es startet keinen Stream von sich aus. Der Host fragt jedes Mal einen Menschen. Ein älterer Host lehnt den Start ganz ab.
- Es sieht weder Passwort noch Stream-Schlüssel noch Dateipfade und kein Bild deines Bildschirms.
- Es fügt keine neuen Quellen hinzu und ändert keine Einstellungen von OBS.
- Reißt die Verbindung ab, wiederholt es nichts von selbst.

## Marken

Kapitel schreibt OBS nur in Aufnahmen im Format Hybrid MP4. Deshalb führt das Modul eigene Marken mit der Zeit ab
Aufnahmestart. Sie gelten für jedes Format und bleiben über einen Neustart. Startet jemand in OBS eine neue Aufnahme, während
das Modul nicht hinsieht, erkennt es das erst, wenn die Zeit kleiner ist als bei der letzten Marke.

## Aufnahme an den Clipper

Der Knopf „An den Clipper geben“ erscheint nach einer fertigen Aufnahme. Der Host legt die Datei in den Clipper, legt dort ein
Projekt an und reicht die Marken dieser Aufnahme als Vorschläge ein. Geschnitten wird nur im Clipper, und dort entscheidest du.
Das Modul sieht dabei nur den Dateinamen, nie den Ordner.

- Liegen Aufnahme und Clipper auf demselben Laufwerk, braucht das keinen zusätzlichen Platz. Löschst du die Aufnahme, gibt
  Windows den Platz erst frei, wenn sie auch im Clipper gelöscht ist. Sonst entsteht eine Kopie.
- Es geht nur mit Aufnahmen, die seit dem Start des Hosts beendet wurden.
- Es braucht einen Host, der `kern_leitung_obs_clipper` kennt, und den installierten Clipper.

## Was hier liegt

| Teil | Ort |
|---|---|
| Zustand und Ansicht | [`src/lib.rs`](src/lib.rs) |
| Werkzeuge für KI, Abläufe und andere Module | [`src/werkzeuge.rs`](src/werkzeuge.rs), beschrieben in [`schnittstellen/obs-1.json`](schnittstellen/obs-1.json) |
| Befehle an OBS und der Stand | [`src/leitung.rs`](src/leitung.rs) |
| Bewegungen | [`src/bewegung.rs`](src/bewegung.rs) |
| Marken | [`src/marken.rs`](src/marken.rs) |
| Feste Werte | [`daten/grenzen.json`](daten/grenzen.json) |

## Prüfen

```
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo build --release --target wasm32-unknown-unknown
```

## Lizenz

MIT oder Apache-2.0, nach deiner Wahl. Das Modul enthält keinen Code aus OBS Studio und gehört nicht zum OBS-Projekt.
