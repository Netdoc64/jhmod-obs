//! Die Leitung des Hosts zu OBS Studio: Befehle schicken und den Stand lesen.
//!
//! Das Modul kennt weder Adresse noch Passwort. Es nennt Befehle, der Host prüft sie gegen seine Liste und schickt sie.
//! Jede Antwort bringt den Stand mit, den OBS nach dem letzten Schritt gemeldet hat.

use jhmod_modul::{json, werkzeug, Antwort, Map, Value};

use crate::bewegung::{Lage, Leinwand};

/// Name der Datenquelle des Hosts, die jede Änderung des Standes meldet.
pub const STROM: &str = "leitung_obs";
const STAND: &str = "kern_leitung_obs_stand";
const SENDEN: &str = "kern_leitung_obs_senden";
const CLIPPER: &str = "kern_leitung_obs_clipper";

/// Feste Werte aus `daten/grenzen.json`.
#[derive(Debug, Clone)]
pub struct Grenzen {
    pub schritte_max: usize,
    pub args_max_bytes: usize,
    pub bilder_max: u64,
    pub dauer_max_ms: u64,
    pub dauer_vorgabe_ms: u64,
    pub huepf_hoehe: f64,
    pub bahn_punkte_max: usize,
    pub bestaetigen_bilder: u64,
    pub bestaetigen_versuche: u64,
    pub szenen_mit_quellen: usize,
    pub marken_max: usize,
    pub marke_text_zeichen: usize,
    pub marken_ansicht: usize,
    pub marken_ausgabe: usize,
    pub szenen_ansicht: usize,
    pub meldung_takte: u64,
}

impl Grenzen {
    /// Die Datei ist einkompiliert und ein Test prüft sie; ein fehlender Wert zählt als 0 und tut damit nichts.
    pub fn laden() -> Self {
        let v: Value = serde_aus(include_str!("../daten/grenzen.json"));
        let z = |k: &str| v[k].as_u64().unwrap_or(0);
        Self {
            schritte_max: z("schritteMax") as usize,
            args_max_bytes: z("argsMaxBytes") as usize,
            bilder_max: z("bilderMax"),
            dauer_max_ms: z("dauerMaxMs"),
            dauer_vorgabe_ms: z("dauerVorgabeMs"),
            huepf_hoehe: v["huepfHoeheAnteil"].as_f64().unwrap_or(0.0),
            bahn_punkte_max: z("bahnPunkteMax") as usize,
            bestaetigen_bilder: z("bestaetigenBilder"),
            bestaetigen_versuche: z("bestaetigenVersuche"),
            szenen_mit_quellen: z("szenenMitQuellen") as usize,
            marken_max: z("markenMax") as usize,
            marke_text_zeichen: z("markeTextZeichen") as usize,
            marken_ansicht: z("markenAnsicht") as usize,
            marken_ausgabe: z("markenAusgabe") as usize,
            szenen_ansicht: z("szenenAnsicht") as usize,
            meldung_takte: z("meldungTakte"),
        }
    }
}

/// JSON-Text lesen; Unlesbares ist `null`.
pub fn serde_aus(text: &str) -> Value {
    text.parse().unwrap_or(Value::Null)
}

/// Abweisung mit Grund und nächstem Schritt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Nein {
    pub code: String,
    pub message: String,
    pub next: String,
}

pub fn nein(code: &str, message: impl Into<String>, next: impl Into<String>) -> Nein {
    Nein { code: code.into(), message: message.into(), next: next.into() }
}

impl Nein {
    pub fn wert(&self) -> Value {
        json!({ "ok": false, "code": self.code, "message": self.message, "next": self.next })
    }

    /// Ein Satz für den Menschen, ohne Fehlernummer.
    pub fn satz(&self) -> String {
        match self.next.as_str() {
            "" => self.message.clone(),
            n => format!("{} {n}", self.message),
        }
    }
}

fn rufen(name: &str, args: &Value) -> Result<Value, Nein> {
    match werkzeug(name, args) {
        Antwort::Ok(v) => Ok(v),
        Antwort::Abgewiesen { code, message, next } => Err(nein(&code, message, next.unwrap_or_default())),
        Antwort::Fehler(f) => Err(nein(
            "host_fehler",
            format!("Der Host hat nicht geantwortet: {f}."),
            "Den Stand lesen, nicht blind wiederholen.",
        )),
    }
}

/// Eine fertige Aufnahme, wie der Host sie nennt: Kennung und Dateiname, nie der Ordner.
#[derive(Debug, Clone, PartialEq)]
pub struct Aufnahme {
    pub kennung: String,
    pub name: String,
    /// `nein`, `laeuft`, `fertig` oder `fehler`
    pub clipper: String,
}

/// Gibt eine Aufnahme an den Clipper. Der Host legt auch beim zweiten Mal nichts doppelt an.
pub fn an_clipper(args: &Value) -> Result<Value, Nein> {
    rufen(CLIPPER, args)
}

/// Der Stand von OBS, so wie der Host ihn liefert.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Stand {
    pub verbunden: bool,
    daten: Value,
    gemessen_ms: u64,
    grund: String,
    meldung: String,
    hinweis: String,
}

impl Stand {
    pub fn aus(v: &Value) -> Stand {
        let t = |k: &str| v[k].as_str().unwrap_or_default().to_string();
        Stand {
            verbunden: v["verbunden"] == true,
            daten: v["daten"].clone(),
            gemessen_ms: v["gemessen_ms"].as_u64().unwrap_or(0),
            grund: t("grund"),
            meldung: t("meldung"),
            hinweis: t("hinweis"),
        }
    }

    pub fn lesen() -> Result<Stand, Nein> {
        rufen(STAND, &json!({})).map(|v| Stand::aus(&v))
    }

    /// Warum OBS nicht verbunden ist.
    pub fn getrennt(&self) -> Option<Nein> {
        (!self.verbunden).then(|| {
            let grund = if self.grund.is_empty() { "kern_leitung_getrennt" } else { &self.grund };
            let meldung = if self.meldung.is_empty() { "OBS Studio ist nicht verbunden." } else { &self.meldung };
            nein(grund, meldung, self.hinweis.clone())
        })
    }

    /// Szenen, oben in OBS zuerst. OBS zählt von unten.
    pub fn szenen(&self) -> Vec<String> {
        let mut l: Vec<(i64, String)> = self.daten["szenen"]["scenes"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|s| Some((s["sceneIndex"].as_i64().unwrap_or(0), s["sceneName"].as_str()?.to_string())))
            .collect();
        l.sort_by_key(|(i, _)| -i);
        l.into_iter().map(|(_, n)| n).collect()
    }

    pub fn szene(&self) -> Option<String> {
        self.daten["szenen"]["currentProgramSceneName"].as_str().map(str::to_string)
    }

    pub fn vorschau(&self) -> Option<String> {
        self.daten["szenen"]["currentPreviewSceneName"].as_str().map(str::to_string)
    }

    /// `None`: OBS hat es nicht gemeldet. Das ist nicht dasselbe wie „läuft nicht“.
    pub fn live(&self) -> Option<bool> {
        self.daten["stream"]["outputActive"].as_bool()
    }

    pub fn nimmt_auf(&self) -> Option<bool> {
        self.daten["aufnahme"]["outputActive"].as_bool()
    }

    pub fn pause(&self) -> bool {
        self.daten["aufnahme"]["outputPaused"] == true
    }

    pub fn stream_neu(&self) -> bool {
        self.daten["stream"]["outputReconnecting"] == true
    }

    pub fn aufnahme_ms(&self) -> u64 {
        zahl(&self.daten["aufnahme"]["outputDuration"])
    }

    /// Verlorene Bilder in Prozent, sobald es welche gibt.
    pub fn verloren_prozent(&self) -> Option<f64> {
        let s = &self.daten["stream"];
        let (weg, alle) = (zahl(&s["outputSkippedFrames"]), zahl(&s["outputTotalFrames"]));
        (weg > 0 && alle > 0).then_some(weg as f64 * 100.0 / alle as f64)
    }

    /// So lange lief der Stream beim letzten Stand. Der Host liest ihn alle paar Sekunden neu.
    pub fn stream_ms(&self) -> u64 {
        zahl(&self.daten["stream"]["outputDuration"])
    }

    /// Fertige Aufnahmen seit dem Start des Hosts, neueste zuerst. Ein älterer Host nennt keine.
    pub fn aufnahmen(&self) -> Vec<Aufnahme> {
        let t = |v: &Value, k: &str| v[k].as_str().unwrap_or_default().to_string();
        let l = self.daten["aufnahmen"].as_array().into_iter().flatten();
        l.map(|a| Aufnahme { kennung: t(a, "kennung"), name: t(a, "name"), clipper: t(a, "clipper") }).collect()
    }

    /// Wann der Stand gelesen wurde, Millisekunden seit 1970; 0: unbekannt.
    pub fn gemessen_ms(&self) -> u64 {
        self.gemessen_ms
    }

    /// Toneingänge mit ihrem Zustand, `None` wenn unbekannt.
    pub fn ton(&self) -> Vec<(String, Option<bool>)> {
        self.daten["ton"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(n, v)| (n.clone(), v["inputMuted"].as_bool()))
            .collect()
    }

    /// Der Stand mit festen Feldnamen, für `bietet`. Was OBS nicht gemeldet hat, ist `null`.
    pub fn wert(&self) -> Value {
        let unbekannt: Vec<&str> =
            [("szenen", "szenen"), ("stream", "stream"), ("aufnahme", "aufnahme"), ("ton", "ton")]
                .into_iter()
                .filter(|(k, _)| self.verbunden && !self.daten[*k].is_object())
                .map(|(_, n)| n)
                .collect();
        let stream = self.live().map(|l| {
            json!({ "laeuft": l, "verbindetNeu": self.stream_neu(),
                "dauer_ms": zahl(&self.daten["stream"]["outputDuration"]), "verlorenProzent": self.verloren_prozent().unwrap_or(0.0) })
        });
        let aufnahme =
            self.nimmt_auf().map(|l| json!({ "laeuft": l, "pause": self.pause(), "dauer_ms": self.aufnahme_ms() }));
        let ton: Vec<Value> = self.ton().into_iter().map(|(n, s)| json!({ "name": n, "stumm": s })).collect();
        let warum = self.getrennt();
        json!({
            "verbunden": self.verbunden,
            "obs": self.daten["programm"]["obsVersion"].as_str(),
            "szene": self.szene(),
            "vorschau": self.vorschau(),
            "stream": stream,
            "aufnahme": aufnahme,
            "ton": if self.daten["ton"].is_object() { json!(ton) } else { Value::Null },
            "unbekannt": unbekannt,
            "gemessen_ms": self.gemessen_ms,
            "warum": warum.map(|n| json!({ "code": n.code, "message": n.message, "next": n.next })),
        })
    }
}

pub fn zahl(v: &Value) -> u64 {
    v.as_u64().or_else(|| v.as_f64().map(|f| f.max(0.0) as u64)).unwrap_or(0)
}

/// Ein Schritt für [`senden`].
pub fn schritt(befehl: &str, daten: Value) -> Value {
    match daten.as_object().is_some_and(Map::is_empty) || daten.is_null() {
        true => json!({ "befehl": befehl }),
        false => json!({ "befehl": befehl, "daten": daten }),
    }
}

/// Schickt Schritte in Reihenfolge. Liefert die Daten je Schritt und den Stand danach.
pub fn senden(schritte: Vec<Value>, bildgenau: bool) -> Result<(Vec<Value>, Stand), Nein> {
    let mut args = json!({ "schritte": schritte });
    if bildgenau {
        args["bildgenau"] = json!(true);
    }
    let v = rufen(SENDEN, &args)?;
    let daten = v["schritte"].as_array().into_iter().flatten().map(|s| s["daten"].clone()).collect();
    Ok((daten, Stand::aus(&v["stand"])))
}

/// Bittet den Host, live zu gehen. Er fragt einen Menschen und antwortet sofort: mit dem, was die Vorprüfung fand.
pub fn live_bitten() -> Result<(Option<String>, Stand), Nein> {
    let v = rufen(SENDEN, &json!({ "schritte": [schritt("StartStream", Value::Null)] }))?;
    let pruefung = v["live"]["pruefung"].as_str().filter(|_| v["live"]["gefragt"] == true).map(str::to_string);
    Ok((pruefung, Stand::aus(&v["stand"])))
}

/// Eine Quelle in einer Szene.
#[derive(Debug, Clone, PartialEq)]
pub struct Quelle {
    pub kennung: i64,
    pub name: String,
    pub sichtbar: bool,
    pub gesperrt: bool,
    pub gruppe: bool,
    pub lage: Value,
}

impl Quelle {
    pub fn wert(&self) -> Value {
        json!({ "kennung": self.kennung, "name": self.name, "sichtbar": self.sichtbar,
            "gesperrt": self.gesperrt, "gruppe": self.gruppe })
    }

    /// Dazu, wo sie auf der Leinwand steht; null, wenn OBS es nicht nennt.
    pub fn mit_platz(&self, l: Option<&Leinwand>) -> Value {
        let mut v = self.wert();
        v["platz"] = l.and_then(|l| Lage::aus(&self.lage).map(|p| p.anteile(l))).into();
        v
    }
}

/// Liest die Antwort von `GetSceneItemList`; oben in OBS zuerst.
pub fn quellen_aus(daten: &Value) -> Vec<Quelle> {
    let mut l: Vec<(i64, Quelle)> = daten["sceneItems"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|q| {
            Some((
                q["sceneItemIndex"].as_i64().unwrap_or(0),
                Quelle {
                    kennung: q["sceneItemId"].as_i64()?,
                    name: q["sourceName"].as_str()?.to_string(),
                    sichtbar: q["sceneItemEnabled"] == true,
                    gesperrt: q["sceneItemLocked"] == true,
                    gruppe: q["isGroup"] == true,
                    lage: q["sceneItemTransform"].clone(),
                },
            ))
        })
        .collect();
    l.sort_by_key(|(i, _)| -i);
    l.into_iter().map(|(_, q)| q).collect()
}

pub fn quellen(szene: &str) -> Result<(Vec<Quelle>, Option<Leinwand>, Stand), Nein> {
    let (d, s) = senden(
        vec![schritt("GetVideoSettings", Value::Null), schritt("GetSceneItemList", json!({ "sceneName": szene }))],
        false,
    )?;
    let leer = Value::Null;
    Ok((quellen_aus(d.get(1).unwrap_or(&leer)), d.first().and_then(Leinwand::aus), s))
}
