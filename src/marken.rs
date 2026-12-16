//! Eigene Marken: Stellen in einer Aufnahme mit Zeit ab ihrem Start.
//!
//! Kapitel kann OBS nur in einem Dateiformat schreiben (Hybrid MP4). Eigene Marken gelten für jedes. Sie liegen in der
//! Ablage des Moduls, denn ein Werkzeugruf und die Ansicht teilen nur diese.

use jhmod_modul::{json, speicher, Value};

use crate::leitung::{nein, serde_aus, Grenzen, Nein, Stand};

const ABLAGE: &str = "marken";

#[derive(Debug, Clone, PartialEq)]
pub struct Marke {
    pub id: u64,
    /// Laufende Nummer der Aufnahme, so wie das Modul sie zählt.
    pub aufnahme: u64,
    pub ms: u64,
    pub text: String,
    /// Wann sie gesetzt wurde, Millisekunden seit 1970; 0: unbekannt.
    pub zeit_ms: u64,
}

impl Marke {
    pub fn wert(&self) -> Value {
        json!({ "id": self.id, "aufnahme": self.aufnahme, "ms": self.ms, "text": self.text, "zeit_ms": self.zeit_ms })
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Buch {
    pub liste: Vec<Marke>,
    naechste: u64,
    aufnahme: u64,
    /// Die Aufnahme `aufnahme` läuft noch, soweit das Modul weiß.
    offen: bool,
    letzte_ms: u64,
    /// Datei, die vor der Aufnahme `aufnahme` die neueste war.
    vorher: String,
    /// Die Aufnahme ist zu Ende, ihre Datei aber noch nicht genannt.
    wartet: bool,
    /// Welche Datei zu welcher Aufnahme gehört. Nur Aufnahmen mit Marken stehen hier.
    dateien: Vec<(u64, String)>,
}

/// Der Name der neuesten fertigen Aufnahme.
fn neueste(stand: &Stand) -> String {
    stand.aufnahmen().into_iter().next().map(|a| a.name).unwrap_or_default()
}

impl Buch {
    pub fn laden() -> Buch {
        let v = match speicher::lesen(ABLAGE) {
            Ok(Some(t)) => serde_aus(&t),
            _ => Value::Null,
        };
        let z = |v: &Value, k: &str| v[k].as_u64().unwrap_or(0);
        Buch {
            liste: v["liste"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|m| Marke {
                    id: z(m, "id"),
                    aufnahme: z(m, "aufnahme"),
                    ms: z(m, "ms"),
                    text: m["text"].as_str().unwrap_or_default().to_string(),
                    zeit_ms: z(m, "zeit_ms"),
                })
                .collect(),
            naechste: z(&v, "naechste").max(1),
            aufnahme: z(&v, "aufnahme"),
            offen: v["offen"] == true,
            letzte_ms: z(&v, "letzte_ms"),
            vorher: v["vorher"].as_str().unwrap_or_default().to_string(),
            wartet: v["wartet"] == true,
            dateien: v["dateien"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|d| (z(d, "aufnahme"), d["name"].as_str().unwrap_or_default().to_string()))
                .collect(),
        }
    }

    fn sichern(&self) -> Result<(), Nein> {
        let dateien: Vec<Value> = self.dateien.iter().map(|(a, n)| json!({ "aufnahme": a, "name": n })).collect();
        let v = json!({ "liste": self.liste.iter().map(Marke::wert).collect::<Vec<_>>(), "naechste": self.naechste,
            "aufnahme": self.aufnahme, "offen": self.offen, "letzte_ms": self.letzte_ms,
            "vorher": self.vorher, "wartet": self.wartet, "dateien": dateien });
        speicher::schreiben(ABLAGE, &v.to_string()).map_err(|_| {
            nein("marke_nicht_gesichert", "Die Marke ließ sich nicht sichern.", "Später noch einmal versuchen.")
        })
    }

    /// Merkt sich das Ende einer Aufnahme, damit die nächste Marke zur nächsten Aufnahme zählt, und danach ihre Datei.
    pub fn beobachten(stand: &Stand) {
        let Some(an) = stand.nimmt_auf() else { return };
        let mut b = Buch::laden();
        let alt = b.clone();
        if an {
            // Schon die nächste Aufnahme: deren Datei gehört nicht zu den alten Marken.
            b.wartet = false;
        } else {
            b.wartet |= b.offen;
            b.offen = false;
            let name = neueste(stand);
            if b.wartet && !name.is_empty() && name != b.vorher {
                b.wartet = false;
                b.dateien.push((b.aufnahme, name));
            }
        }
        if b != alt {
            let _ = b.sichern();
        }
    }

    /// Setzt eine Marke bei `ms` in der laufenden Aufnahme.
    pub fn setzen(g: &Grenzen, stand: &Stand, ms: u64, text: &str) -> Result<Marke, Nein> {
        if stand.nimmt_auf() != Some(true) {
            return Err(nein(
                "keine_aufnahme",
                "Es läuft keine Aufnahme, also gibt es keine Stelle zum Markieren.",
                "Zuerst die Aufnahme starten.",
            ));
        }
        let mut b = Buch::laden();
        // Läuft die Uhr rückwärts, hat jemand in OBS neu gestartet, ohne dass das Modul es sah.
        if !b.offen || ms < b.letzte_ms {
            b.aufnahme += 1;
            b.offen = true;
            b.vorher = neueste(stand);
        }
        b.letzte_ms = ms;
        let m = Marke {
            id: b.naechste,
            aufnahme: b.aufnahme,
            ms,
            text: text.trim().chars().filter(|c| !c.is_control()).take(g.marke_text_zeichen).collect(),
            zeit_ms: stand.gemessen_ms(),
        };
        b.naechste += 1;
        b.liste.push(m.clone());
        let zuviel = b.liste.len().saturating_sub(g.marken_max);
        b.liste.drain(..zuviel);
        let erste = b.liste[0].aufnahme;
        b.dateien.retain(|(a, _)| *a >= erste);
        b.sichern()?;
        Ok(m)
    }

    /// Marken zu einer Datei, älteste zuerst.
    pub fn zu_datei<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Marke> {
        let passt = move |a: u64| self.dateien.iter().any(|(b, n)| *b == a && n == name);
        self.liste.iter().filter(move |m| passt(m.aufnahme))
    }

    /// Marken der jüngsten Aufnahme, älteste zuerst.
    pub fn letzte_aufnahme(&self) -> impl Iterator<Item = &Marke> {
        self.liste.iter().filter(|m| m.aufnahme == self.aufnahme)
    }
}

/// `00:12:40`
pub fn uhr(ms: u64) -> String {
    let s = ms / 1000;
    format!("{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
}
