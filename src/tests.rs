//! Tests gegen einen Nachbau von Host und OBS. Er kennt dieselben Befehle und Felder wie die Leitung des Hosts, bricht
//! beim ersten Fehler ab und hängt den Stand nach dem Bündel an.

use std::cell::RefCell;
use std::rc::Rc;

use jhmod_modul::angebot::ereignis_wie_host;
use jhmod_modul::{ersatz, json, ki, speicher, Modul, Value};

use crate::bewegung::{planen, Art, Lage, Leinwand, Platz, Wen};
use crate::leitung::{schritt, serde_aus, Grenzen};
use crate::Obs;

const START_MS: i64 = 1_800_000_000_000;

struct Puppe {
    verbunden: bool,
    freigegeben: bool,
    szene: String,
    live: bool,
    auf: bool,
    /// So viele Wartebündel dauert es, bis Start oder Stopp gemeldet wird.
    traege: u32,
    wunsch: Option<(bool, bool)>,
    aufnahme_ms: u64,
    stumm: Vec<(String, bool)>,
    /// Kennung, Name, sichtbar, gesperrt
    kamera: Vec<(i64, &'static str, bool, bool)>,
    lage: Value,
    hybrid: bool,
    /// Fertige Aufnahmen, neueste zuerst: Name und Stand im Clipper.
    fertig: Vec<(String, &'static str)>,
    /// Was der Clipper antwortet, und was er bekam.
    clipper: Value,
    clipper_rufe: Vec<Value>,
    gesehen: Vec<Value>,
    ungewiss: bool,
    /// Ein Host, der live gehen noch nicht kennt.
    alter_host: bool,
}

impl Default for Puppe {
    fn default() -> Self {
        Puppe {
            verbunden: true,
            freigegeben: true,
            szene: "Spiel".into(),
            live: false,
            auf: false,
            traege: 0,
            wunsch: None,
            aufnahme_ms: 0,
            stumm: vec![("Desktop-Audio".into(), false), ("Mikrofon".into(), false)],
            kamera: vec![
                (1, "Hintergrund", true, true),
                (2, "Kamera", true, false),
                (3, "Logo", false, false),
                (4, "Logo", true, false),
            ],
            lage: json!({ "positionX": 100.0, "positionY": 200.0, "rotation": 0.0, "scaleX": 0.5, "scaleY": 0.5,
                "sourceWidth": 1280.0, "sourceHeight": 720.0, "alignment": 5, "boundsType": "OBS_BOUNDS_NONE",
                "cropLeft": 0, "cropRight": 0, "cropTop": 0, "cropBottom": 0 }),
            hybrid: false,
            fertig: Vec::new(),
            clipper: json!({ "ok": true, "ergebnis": { "zustand": "fertig", "projekt": "spiel", "quelle": "a.mkv", "kandidaten": 1 } }),
            clipper_rufe: Vec::new(),
            gesehen: Vec::new(),
            ungewiss: false,
            alter_host: false,
        }
    }
}

/// Die erlaubten Befehle samt Feldern, so wie der Host sie führt.
const ERLAUBT: &[(&str, &[&str])] = &[
    ("GetVideoSettings", &[]),
    ("GetSceneItemList", &["sceneName"]),
    ("SetCurrentProgramScene", &["sceneName"]),
    ("SetCurrentPreviewScene", &["sceneName"]),
    ("SetSceneItemEnabled", &["sceneName", "sceneItemId", "sceneItemEnabled"]),
    ("GetSceneItemTransform", &["sceneName", "sceneItemId"]),
    ("SetSceneItemTransform", &["sceneName", "sceneItemId", "sceneItemTransform"]),
    ("SetInputMute", &["inputName", "inputMuted"]),
    ("SetInputVolume", &["inputName", "inputVolumeMul"]),
    ("GetRecordStatus", &[]),
    ("StartRecord", &[]),
    ("StopRecord", &[]),
    ("CreateRecordChapter", &["chapterName"]),
    ("SaveReplayBuffer", &[]),
    ("StopStream", &[]),
    ("Sleep", &["sleepFrames"]),
];

impl Puppe {
    fn stand(&self) -> Value {
        if !self.verbunden {
            return json!({ "verbunden": false, "titel": "OBS Studio", "grund": "kern_leitung_getrennt",
                "meldung": "OBS Studio ist nicht erreichbar.", "hinweis": "OBS Studio starten." });
        }
        let ton: jhmod_modul::Map<String, Value> =
            self.stumm.iter().map(|(n, s)| (n.clone(), json!({ "inputMuted": s }))).collect();
        json!({ "verbunden": true, "titel": "OBS Studio", "gemessen_ms": START_MS, "daten": {
            "programm": { "obsVersion": "31.0.0" },
            "szenen": { "currentProgramSceneName": self.szene, "currentPreviewSceneName": null,
                "scenes": [{ "sceneIndex": 0, "sceneName": "Danke" }, { "sceneIndex": 1, "sceneName": "Spiel" }] },
            "stream": { "outputActive": self.live, "outputReconnecting": false, "outputDuration": if self.live { 760_000 } else { 0 },
                "outputSkippedFrames": 0, "outputTotalFrames": 0 },
            "aufnahme": { "outputActive": self.auf, "outputPaused": false, "outputDuration": if self.auf { self.aufnahme_ms } else { 0 } },
            "aufnahmen": self.fertig.iter().enumerate().map(|(i, (n, c))| json!({ "kennung": format!("r{}", self.fertig.len() - i),
                "name": n, "clipper": c })).collect::<Vec<_>>(),
            "ton": ton } })
    }

    fn fehler(nr: usize, befehl: &str, satz: &str) -> Value {
        json!({ "ok": false, "code": "kern_leitung_schritt", "message": format!("Schritt {nr} ({befehl}): {satz}"),
            "next": "Den Stand lesen und den Schritt berichtigen." })
    }

    fn senden(&mut self, args: &Value) -> Value {
        let schritte = args["schritte"].as_array().expect("schritte").clone();
        assert!(schritte.len() <= 64 && args.to_string().len() <= 16384, "Bündel zu groß");
        let mut warten = 0;
        for s in &schritte {
            let name = s["befehl"].as_str().expect("befehl");
            if name == "StartStream" {
                if self.alter_host {
                    return json!({ "ok": false, "code": "kern_leitung_schwelle",
                        "message": "Live gehen geht hier noch nicht.", "next": "Ein Mensch startet den Stream in OBS selbst." });
                }
                assert_eq!(args, &json!({ "schritte": [{ "befehl": "StartStream" }] }), "nur so fragt der Host");
                return json!({ "ok": true, "ergebnis": { "schritte": [], "stand": self.stand(),
                    "live": { "gefragt": true, "pruefung": "Szene „Spiel“.", "meldung": "Ein Mensch wird gefragt." } } });
            }
            let felder =
                ERLAUBT.iter().find(|(n, _)| *n == name).unwrap_or_else(|| panic!("{name} ist nicht erlaubt")).1;
            for k in s["daten"].as_object().into_iter().flatten().map(|(k, _)| k) {
                assert!(felder.contains(&k.as_str()), "{name}: Feld {k} ist nicht erlaubt");
            }
            warten += s["daten"]["sleepFrames"].as_u64().unwrap_or(0);
        }
        assert!(warten <= 300, "zu lange gewartet");
        if self.ungewiss {
            return json!({ "ok": false, "code": "kern_leitung_ungewiss",
                "message": "Die Verbindung riss ab; ob der Befehl ankam, ist unbekannt.", "next": "Erst den Stand lesen, nicht blind wiederholen." });
        }
        let mut aus = Vec::new();
        for (i, s) in schritte.iter().enumerate() {
            let (name, d) = (s["befehl"].as_str().unwrap(), &s["daten"]);
            self.gesehen.push(s.clone());
            let mut daten = Value::Null;
            match name {
                "GetVideoSettings" => {
                    daten = json!({ "baseWidth": 1920, "baseHeight": 1080, "fpsNumerator": 60, "fpsDenominator": 1 });
                }
                "GetSceneItemList" => {
                    let l = self.kamera.iter().enumerate().map(|(i, (id, n, an, zu))| {
                        json!({ "sceneItemIndex": i, "sceneItemId": id, "sourceName": n, "sceneItemEnabled": an,
                            "sceneItemLocked": zu, "isGroup": null, "sceneItemTransform": self.lage })
                    });
                    daten = json!({ "sceneItems": l.collect::<Vec<_>>() });
                }
                "SetCurrentProgramScene" => self.szene = d["sceneName"].as_str().unwrap().into(),
                "SetCurrentPreviewScene" => {
                    return Self::fehler(i + 1, name, "Dafür muss in OBS der Studiomodus an sein.")
                }
                "SetSceneItemEnabled" => {
                    let q = self.kamera.iter_mut().find(|q| q.0 == d["sceneItemId"]).unwrap();
                    q.2 = d["sceneItemEnabled"] == true;
                }
                "SetInputMute" => match self.stumm.iter_mut().find(|(n, _)| d["inputName"] == n.as_str()) {
                    Some(t) => t.1 = d["inputMuted"] == true,
                    None => return Self::fehler(i + 1, name, "Das gibt es in OBS nicht."),
                },
                "SetSceneItemTransform" => {
                    for (k, v) in d["sceneItemTransform"].as_object().unwrap() {
                        self.lage[k] = v.clone();
                    }
                }
                "GetSceneItemTransform" => daten = json!({ "sceneItemTransform": self.lage }),
                "GetRecordStatus" => daten = json!({ "outputActive": self.auf, "outputDuration": self.aufnahme_ms }),
                "StartRecord" => self.wunsch = Some((self.live, true)),
                "StopRecord" => self.wunsch = Some((self.live, false)),
                "StopStream" => self.wunsch = Some((false, self.auf)),
                "CreateRecordChapter" if !self.hybrid => {
                    return Self::fehler(i + 1, name, "OBS hat es versucht, aber nicht geschafft.")
                }
                "SaveReplayBuffer" => return Self::fehler(i + 1, name, "Das läuft gerade nicht."),
                "Sleep" => {
                    assert_eq!(args["bildgenau"], true, "sleepFrames wirkt nur bildgenau");
                    self.traege = self.traege.saturating_sub(1);
                }
                _ => {}
            }
            aus.push(if daten.is_null() {
                json!({ "befehl": name })
            } else {
                json!({ "befehl": name, "daten": daten })
            });
        }
        if self.traege == 0 {
            if let Some((l, a)) = self.wunsch.take() {
                if self.auf && !a {
                    let n = self.fertig.len() + 1;
                    self.fertig.insert(0, (format!("Aufnahme {n}.mkv"), "nein"));
                }
                (self.live, self.auf) = (l, a);
            }
        }
        json!({ "ok": true, "ergebnis": { "schritte": aus, "stand": self.stand() } })
    }
}

fn obs(p: Puppe) -> (Obs, Rc<RefCell<Puppe>>) {
    speicher::ersatz_leeren();
    let p = Rc::new(RefCell::new(p));
    let q = p.clone();
    ersatz::setzen(move |name, args| {
        let mut p = q.borrow_mut();
        if !p.freigegeben {
            return json!({ "ok": false, "code": "faehigkeit_nicht_freigegeben", "message": "Das Modul darf OBS noch nicht steuern.",
                "next": "Ein Mensch gibt es am Host frei." });
        }
        match name {
            "kern_leitung_obs_stand" => json!({ "ok": true, "ergebnis": p.stand() }),
            "kern_leitung_obs_senden" => p.senden(args),
            "kern_leitung_obs_clipper" => {
                p.clipper_rufe.push(args.clone());
                p.clipper.clone()
            }
            n => panic!("unbekanntes Werkzeug {n}"),
        }
    });
    let mut m = Obs::neu();
    ereignis_wie_host(&mut m, json!({ "art": "start" }));
    (m, p)
}

fn ruf(m: &mut Obs, name: &str, args: Value) -> Value {
    let v = ereignis_wie_host(m, json!({ "art": "eingabe", "id": name, "wert": args.to_string() }));
    assert_eq!(v["antwort"]["werkzeug"], name);
    v["antwort"]["wert"].clone()
}

fn klick(m: &mut Obs, id: &str) -> String {
    ereignis_wie_host(m, json!({ "art": "knopf", "id": id })).to_string()
}

fn knopf_id(m: &Obs, text: &str) -> String {
    fn suche(v: &Value, text: &str) -> Option<String> {
        if v.get("stil").is_some() && v["text"] == text {
            return v["id"].as_str().map(str::to_string);
        }
        match v {
            Value::Array(l) => l.iter().find_map(|x| suche(x, text)),
            Value::Object(o) => o.values().find_map(|x| suche(x, text)),
            _ => None,
        }
    }
    suche(&m.ansicht().wert(), text).unwrap_or_else(|| panic!("Knopf {text} fehlt"))
}

#[test]
fn grenzen_sind_vollstaendig() {
    let v = serde_aus(include_str!("../daten/grenzen.json"));
    assert!(v["schritteMax"].as_u64().is_some_and(|n| n <= 64));
    assert!(v["bilderMax"].as_u64().is_some_and(|n| n <= 300));
    let g = Grenzen::laden();
    assert!(g.args_max_bytes > 0 && g.args_max_bytes <= 16384 && g.huepf_hoehe > 0.0);
    for n in [
        g.schritte_max as u64,
        g.bilder_max,
        g.dauer_max_ms,
        g.dauer_vorgabe_ms,
        g.bestaetigen_bilder,
        g.bestaetigen_versuche,
        g.szenen_mit_quellen as u64,
        g.marken_max as u64,
        g.marke_text_zeichen as u64,
        g.marken_ansicht as u64,
        g.marken_ausgabe as u64,
        g.szenen_ansicht as u64,
        g.meldung_takte,
    ] {
        assert!(n > 0);
    }
}

#[test]
fn ki_karte_gueltig() {
    // Das SDK 5.3.0 vergleicht die Karte nur mit `werkzeuge`. Der Host erlaubt auch, was in `bietet` steht.
    let mut m = serde_aus(include_str!("../jhmod.json"));
    let bietet = m["bietet"].as_array().cloned().unwrap_or_default();
    m["werkzeuge"].as_array_mut().unwrap().extend(bietet);
    let b = ki::pruefen(&m, Some(include_bytes!("../ki.md")));
    assert!(b.is_empty(), "{b:?}");
}

#[test]
fn ansicht_zeigt_die_lage_gross() {
    let (m, _) = obs(Puppe::default());
    let v = m.ansicht().wert();
    assert_eq!(v["ansicht"], 1);
    assert_eq!(v["inhalt"][0]["titel"], "NICHT LIVE");
    assert!(v.to_string().contains("Szene: Spiel"));

    let (m, _) = obs(Puppe { live: true, auf: true, aufnahme_ms: 5000, ..Default::default() });
    let v = m.ansicht().wert();
    assert_eq!(v["inhalt"][0]["titel"], "LIVE seit 00:12:40");
    let t = v.to_string();
    assert!(t.contains("AUFNAHME 00:00:05") && t.contains("Stream beenden") && t.contains("nachfrage"));
}

#[test]
fn der_datenstrom_erneuert_die_lage() {
    let (mut m, p) = obs(Puppe::default());
    p.borrow_mut().live = true;
    let daten = p.borrow().stand();
    let v = ereignis_wie_host(&mut m, json!({ "art": "strom", "quelle": "leitung_obs", "v": 1, "daten": daten }));
    assert_eq!(v["inhalt"][0]["titel"], "LIVE seit 00:12:40");
}

#[test]
fn getrennt_nennt_den_naechsten_schritt_und_keine_fehlernummer() {
    let (m, _) = obs(Puppe { verbunden: false, ..Default::default() });
    let t = m.ansicht().json();
    assert!(t.contains("OBS ist nicht verbunden") && t.contains("So geht es weiter: OBS Studio starten."));
    assert!(!t.contains("kern_leitung"));

    let (m, _) = obs(Puppe { freigegeben: false, ..Default::default() });
    let t = m.ansicht().json();
    assert!(t.contains("Das Modul darf OBS noch nicht steuern.") && t.contains("Ein Mensch gibt es am Host frei."));
}

#[test]
fn ein_abriss_waehrend_des_streams_wird_nicht_zu_nicht_live() {
    let (mut m, p) = obs(Puppe { live: true, ..Default::default() });
    p.borrow_mut().verbunden = false;
    let t = ereignis_wie_host(&mut m, json!({ "art": "takt" })).to_string();
    assert!(t.contains("Vorhin lief ein Stream.") && !t.contains("NICHT LIVE"));
    assert_eq!(p.borrow().gesehen.len(), 0, "nach einem Abriss wird nichts gesendet");
}

#[test]
fn szene_per_klick_und_per_ruf() {
    let (mut m, p) = obs(Puppe::default());
    let id = knopf_id(&m, "Danke");
    assert!(klick(&mut m, &id).contains("Szene „Danke“ läuft."));
    assert_eq!(p.borrow().szene, "Danke");

    let a = ruf(&mut m, "obs_szene_setzen", json!({ "szene": "spiel" }));
    assert_eq!((&a["ok"], &a["stand"]["szene"]), (&json!(true), &json!("Spiel")));
    let a = ruf(&mut m, "obs_szene_setzen", json!({ "szene": "Pause" }));
    assert_eq!(a["code"], "szene_unbekannt");
    assert_eq!(a["next"], "Es gibt: Spiel, Danke.");
    let a = ruf(&mut m, "obs_szene_setzen", json!({ "szene": "Danke", "ziel": "vorschau" }));
    assert_eq!(a["code"], "kern_leitung_schritt");
    assert!(a["message"].as_str().unwrap().contains("Studiomodus"));
}

#[test]
fn mikro_stumm_per_klick() {
    let (mut m, p) = obs(Puppe::default());
    p.borrow_mut().stumm.remove(0);
    ereignis_wie_host(&mut m, json!({ "art": "takt" }));
    let id = knopf_id(&m, "Stumm schalten");
    assert!(klick(&mut m, &id).contains("„Mikrofon“ ist stumm."));
    assert!(p.borrow().stumm[0].1);
    let id = knopf_id(&m, "Einschalten");
    klick(&mut m, &id);
    assert!(!p.borrow().stumm[0].1);
    // Eine Meldung steht nicht ewig: der Stand kann sich inzwischen in OBS geändert haben.
    for _ in 0..Grenzen::laden().meldung_takte {
        assert!(m.ansicht().json().contains("ist wieder an."));
        ereignis_wie_host(&mut m, json!({ "art": "takt" }));
    }
    assert!(!m.ansicht().json().contains("ist wieder an."));
}

#[test]
fn quelle_zeigen_verbergen_und_mehrfach() {
    let (mut m, p) = obs(Puppe::default());
    let a = ruf(&mut m, "obs_quelle_setzen", json!({ "quelle": "kamera", "sichtbar": false }));
    assert_eq!(
        a["quelle"],
        json!({ "kennung": 2, "name": "Kamera", "sichtbar": false, "gesperrt": false, "gruppe": false })
    );
    assert!(!p.borrow().kamera[1].2);

    let a = ruf(&mut m, "obs_quelle_setzen", json!({ "quelle": "Logo", "sichtbar": true }));
    assert_eq!((&a["code"], &a["next"]), (&json!("quelle_mehrfach"), &json!("Mit kennung wählen: 4, 3.")));
    let a = ruf(&mut m, "obs_quelle_setzen", json!({ "kennung": 3, "sichtbar": true }));
    assert_eq!(a["quelle"]["sichtbar"], true);
    let a = ruf(&mut m, "obs_quelle_setzen", json!({ "quelle": "Chat", "sichtbar": true }));
    assert_eq!(a["code"], "quelle_unbekannt");
    for falsch in [
        json!({ "quelle": "Kamera" }),
        json!({ "quelle": "Mikrofon", "lautstaerke": 130 }),
        json!({ "quelle": "Kamera", "sichtbar": "ja" }),
    ] {
        assert_eq!(ruf(&mut m, "obs_quelle_setzen", falsch)["code"], "angabe_ungueltig");
    }

    let a = ruf(&mut m, "obs_quelle_setzen", json!({ "quelle": "mikrofon", "lautstaerke": 50, "stumm": true }));
    assert_eq!((&a["ok"], &a["name"]), (&json!(true), &json!("Mikrofon")));
    let l = p.borrow().gesehen.iter().rev().find(|s| s["befehl"] == "SetInputVolume").cloned().unwrap();
    assert_eq!(l["daten"]["inputVolumeMul"], 0.125);

    klick(&mut m, "quellen");
    let id = knopf_id(&m, "Zeigen");
    assert_eq!(id, "quelle:2");
    assert!(klick(&mut m, &id).contains("„Kamera“ ist zu sehen."));
}

#[test]
fn aufnahme_wartet_auf_die_meldung_von_obs() {
    let (mut m, p) = obs(Puppe { traege: 3, ..Default::default() });
    let a = ruf(&mut m, "obs_aufnahme", json!({ "tat": "start" }));
    assert_eq!((&a["bestaetigt"], &a["stand"]["aufnahme"]["laeuft"]), (&json!(true), &json!(true)));
    let vorher = p.borrow().gesehen.len();
    let a = ruf(&mut m, "obs_aufnahme", json!({ "tat": "start" }));
    assert_eq!((&a["ok"], &a["geaendert"]), (&json!(true), &json!(false)));
    assert_eq!(p.borrow().gesehen.len(), vorher, "läuft schon: nichts wird gesendet");

    let (mut m, _) = obs(Puppe { traege: 99, ..Default::default() });
    let a = ruf(&mut m, "obs_aufnahme", json!({ "tat": "start" }));
    assert_eq!(
        (&a["ok"], &a["bestaetigt"], &a["stand"]["aufnahme"]["laeuft"]),
        (&json!(true), &json!(false), &json!(false))
    );
    let id = knopf_id(&m, "Aufnahme starten");
    assert!(klick(&mut m, &id).contains("noch nicht gemeldet"));
}

#[test]
fn ungewiss_wird_nie_wiederholt() {
    let (mut m, p) = obs(Puppe { ungewiss: true, ..Default::default() });
    let rufe = Rc::new(RefCell::new(0));
    let (z, q) = (rufe.clone(), p.clone());
    ersatz::setzen(move |name, args| match name {
        "kern_leitung_obs_stand" => json!({ "ok": true, "ergebnis": q.borrow().stand() }),
        _ => {
            *z.borrow_mut() += 1;
            q.borrow_mut().senden(args)
        }
    });
    let a = ruf(&mut m, "obs_aufnahme", json!({ "tat": "start" }));
    assert_eq!(a["code"], "kern_leitung_ungewiss");
    assert_eq!(*rufe.borrow(), 1);
}

#[test]
fn marken_zaehlen_je_aufnahme_und_ueberleben_einen_neustart() {
    let (mut m, p) = obs(Puppe::default());
    let a = ruf(&mut m, "obs_aufnahme", json!({ "tat": "marke", "text": "Tor" }));
    assert_eq!(a["code"], "keine_aufnahme");

    (p.borrow_mut().auf, p.borrow_mut().aufnahme_ms) = (true, 10_000);
    let a = ruf(&mut m, "obs_aufnahme", json!({ "tat": "marke", "text": " Tor\n" }));
    assert_eq!(a["marke"], json!({ "id": 1, "aufnahme": 1, "ms": 10_000, "text": "Tor", "zeit_ms": START_MS }));
    assert_eq!(a["kapitel"], false);
    p.borrow_mut().hybrid = true;
    p.borrow_mut().aufnahme_ms = 20_000;
    let v = ereignis_wie_host(
        &mut m,
        json!({ "art": "formular", "id": "marke", "knopf": "setzen", "werte": { "text": "" } }),
    );
    assert!(v.to_string().contains("00:00:20  Marke 2"));

    // Ende in OBS, neue Aufnahme: die nächste Marke gehört zu ihr.
    p.borrow_mut().auf = false;
    ereignis_wie_host(&mut m, json!({ "art": "takt" }));
    assert!(m.ansicht().json().contains("Marken der letzten Aufnahme"));
    p.borrow_mut().auf = true;
    assert_eq!(ruf(&mut m, "obs_aufnahme", json!({ "tat": "marke" }))["marke"]["aufnahme"], 2);
    // Neustart, den niemand sah: die Uhr läuft rückwärts.
    p.borrow_mut().aufnahme_ms = 500;
    assert_eq!(ruf(&mut m, "obs_aufnahme", json!({ "tat": "marke" }))["marke"]["aufnahme"], 3);

    let mut neu = Obs::neu();
    let a = ruf(&mut neu, "obs_marken", json!({ "nach": 2 }));
    assert_eq!(a["marken"].as_array().unwrap().len(), 2);
    assert_eq!((&a["nach"], &a["letzte"]), (&json!(4), &json!(4)));
    assert_eq!(ruf(&mut neu, "obs_marken", json!({ "nach": 4 }))["nach"], 4);
}

#[test]
fn marken_wachsen_nicht_endlos() {
    let (mut m, p) = obs(Puppe { auf: true, ..Default::default() });
    let max = Grenzen::laden().marken_max;
    for i in 0..max + 5 {
        p.borrow_mut().aufnahme_ms = i as u64 * 1000;
        ruf(&mut m, "obs_aufnahme", json!({ "tat": "marke", "text": "x".repeat(500) }));
    }
    let a = ruf(&mut m, "obs_marken", json!({}));
    assert_eq!(a["marken"][0]["id"], 6);
    assert_eq!(a["marken"][0]["text"].as_str().unwrap().len(), Grenzen::laden().marke_text_zeichen);
    assert_eq!(a["letzte"], max as u64 + 5);
}

#[test]
fn stream_stoppt_und_der_start_fragt_einen_menschen() {
    let (mut m, p) = obs(Puppe { live: true, traege: 2, ..Default::default() });
    let id = knopf_id(&m, "Stream beenden");
    assert!(klick(&mut m, &id).contains("Der Stream ist beendet."));
    assert!(!p.borrow().live);
    let a = ruf(&mut m, "obs_stream", json!({ "tat": "start" }));
    assert_eq!(
        (&a["gefragt"], &a["bestaetigt"], &a["pruefung"]),
        (&json!(true), &json!(false), &json!("Szene „Spiel“."))
    );
    let id = knopf_id(&m, "Live gehen");
    assert!(klick(&mut m, &id).contains("Bestätige im Fenster"));
    assert!(!p.borrow().live, "das Modul selbst startet nichts");
    p.borrow_mut().alter_host = true;
    assert_eq!(ruf(&mut m, "obs_stream", json!({ "tat": "start" }))["code"], "kern_leitung_schwelle");
    assert_eq!(ruf(&mut m, "obs_stream", json!({}))["code"], "angabe_ungueltig");
}

#[test]
fn bewegen_meint_die_mitte_und_liest_zurueck() {
    let (mut m, p) = obs(Puppe::default());
    let a =
        ruf(&mut m, "obs_bewegen", json!({ "quelle": "Kamera", "x": 0.5, "y": 0.5, "breite": 0.5, "dauer_ms": 500 }));
    assert_eq!(a["platz"], json!({ "x": 0.5, "y": 0.5, "breite": 0.5, "drehung": 0.0 }), "{a}");
    assert_eq!(a["dauer_ms"], 500);
    // 960 x 540 um die Mitte von 1920 x 1080
    assert_eq!((&p.borrow().lage["positionX"], &p.borrow().lage["positionY"]), (&json!(480.0), &json!(270.0)));

    let a = ruf(&mut m, "obs_bewegen", json!({ "quelle": "Kamera", "drehung": 90 }));
    assert_eq!((&a["platz"]["x"], &a["platz"]["y"], &a["platz"]["drehung"]), (&json!(0.5), &json!(0.5), &json!(90.0)));

    let vorher = p.borrow().lage.clone();
    let a = ruf(&mut m, "obs_bewegen", json!({ "quelle": "Kamera", "art": "huepfen" }));
    assert_eq!(a["ok"], true);
    assert_eq!(p.borrow().lage, vorher, "nach dem Hüpfen steht sie wieder am Platz");

    let a = ruf(&mut m, "obs_bewegen", json!({ "quelle": "Hintergrund", "x": 0 }));
    assert_eq!(a["code"], "quelle_gesperrt");
    for falsch in [
        json!({ "quelle": "Kamera" }),
        json!({ "quelle": "Kamera", "x": 9 }),
        json!({ "quelle": "Kamera", "x": 0, "art": "wild" }),
        json!({ "x": 0 }),
    ] {
        assert_eq!(ruf(&mut m, "obs_bewegen", falsch)["code"], "angabe_ungueltig");
    }
}

#[test]
fn jede_bewegung_passt_in_die_grenzen() {
    let g = Grenzen::laden();
    let lage = Lage::aus(&Puppe::default().lage).unwrap();
    let start = lage.platz();
    let ziel = Platz { x: start.x + 700.0, y: start.y - 90.0, faktor: 1.7, drehung: 33.0 };
    for bilder in [24.0, 60.0, 144.0, 240.0] {
        let l = Leinwand { breite: 1920.0, hoehe: 1080.0, bilder };
        for ms in [0, 1, 40, 600, 5000] {
            for szene in ["S", &"ä".repeat(1500)] {
                let p = planen(&g, &l, &Wen { szene, kennung: 7, lage: &lage }, &ziel, Art::Huepfen, ms);
                assert!(p.schritte.len() <= 64 && p.schritte.len() >= 3);
                assert!(json!({ "schritte": p.schritte, "bildgenau": true }).to_string().len() <= 16384);
                let warten: u64 = p
                    .schritte
                    .iter()
                    .filter_map(|s| s["daten"]["sleepFrames"].as_u64())
                    .collect::<Vec<_>>()
                    .iter()
                    .sum();
                assert!((1..=300).contains(&warten));
                assert!(
                    p.schritte.iter().all(|s| s["daten"]["sleepFrames"] != 0),
                    "ein Schritt ohne Warten fiele ins selbe Bild"
                );
                assert!(p.dauer_ms < 9000, "ein Bündel bleibt unter der Frist des Hosts");
            }
        }
    }
}

#[test]
fn der_weg_ist_stetig() {
    let g = Grenzen::laden();
    let lage = Lage::aus(&Puppe::default().lage).unwrap();
    let start = lage.platz();
    let ziel = Platz { x: start.x + 600.0, ..start };
    let l = Leinwand { breite: 1920.0, hoehe: 1080.0, bilder: 60.0 };
    for art in [Art::Sanft, Art::Gerade] {
        let p = planen(&g, &l, &Wen { szene: "S", kennung: 1, lage: &lage }, &ziel, art, 500);
        let x: Vec<f64> =
            p.schritte.iter().filter_map(|s| s["daten"]["sceneItemTransform"]["positionX"].as_f64()).collect();
        assert!(x.windows(2).all(|w| w[0] < w[1]), "{x:?}");
        assert_eq!(*x.last().unwrap(), 700.0);
    }
}

#[test]
fn rahmen_und_ausrichtung() {
    // Mit Rahmen gilt dessen Größe, und der Anker kann in der Mitte liegen.
    let l = Lage::aus(&json!({ "positionX": 500.0, "positionY": 300.0, "alignment": 0, "boundsType": "OBS_BOUNDS_SCALE_INNER",
        "boundsWidth": 400.0, "boundsHeight": 200.0, "scaleX": 9.0, "scaleY": 9.0, "sourceWidth": 10.0, "sourceHeight": 10.0 }))
    .unwrap();
    assert_eq!((l.platz().x, l.platz().y, l.breite), (500.0, 300.0, 400.0));
    let g = Grenzen::laden();
    let w = Leinwand { breite: 1920.0, hoehe: 1080.0, bilder: 60.0 };
    let p =
        planen(&g, &w, &Wen { szene: "S", kennung: 1, lage: &l }, &Platz { faktor: 2.0, ..l.platz() }, Art::Gerade, 0);
    let t = &p.schritte[1]["daten"]["sceneItemTransform"];
    assert_eq!((&t["boundsWidth"], &t["scaleX"]), (&json!(800.0), &Value::Null));
    // Rechts unten verankert, mit Beschnitt.
    let l = Lage::aus(&json!({ "positionX": 1000.0, "positionY": 500.0, "alignment": 10, "boundsType": "OBS_BOUNDS_NONE", "scaleX": 1.0,
        "scaleY": 1.0, "sourceWidth": 300.0, "sourceHeight": 100.0, "cropLeft": 100 }))
    .unwrap();
    assert_eq!((l.platz().x, l.platz().y), (900.0, 450.0));
}

#[test]
fn getrennt_bleibt_jedes_handeln_aus() {
    let (mut m, p) = obs(Puppe { verbunden: false, ..Default::default() });
    for (w, a) in [
        ("obs_szenen", json!({})),
        ("obs_szene_setzen", json!({ "szene": "Danke" })),
        ("obs_quelle_setzen", json!({ "quelle": "Mikrofon", "stumm": true })),
        ("obs_aufnahme", json!({ "tat": "start" })),
        ("obs_stream", json!({ "tat": "stopp" })),
        ("obs_bewegen", json!({ "quelle": "Kamera", "x": 0 })),
    ] {
        let r = ruf(&mut m, w, a);
        assert_eq!(
            (&r["ok"], &r["code"], &r["next"]),
            (&json!(false), &json!("kern_leitung_getrennt"), &json!("OBS Studio starten.")),
            "{w}"
        );
    }
    let s = ruf(&mut m, "obs_stand", json!({}));
    assert_eq!(
        (&s["ok"], &s["stand"]["verbunden"], &s["stand"]["stream"]),
        (&json!(true), &json!(false), &Value::Null)
    );
    assert!(p.borrow().gesehen.is_empty());
}

#[test]
fn zu_grosse_angaben_sind_unbekannt_und_nicht_aus() {
    let (mut m, _) = obs(Puppe::default());
    let daten = json!({ "verbunden": true, "gemessen_ms": START_MS, "daten": { "programm": { "obsVersion": "31.0.0" }, "gekuerzt": ["szenen"] } });
    let v = ereignis_wie_host(&mut m, json!({ "art": "strom", "quelle": "leitung_obs", "v": 1, "daten": daten }));
    let t = v.to_string();
    assert!(t.contains("Ob ein Stream läuft, ist unbekannt") && t.contains("zu viele Szenen"));
}

#[test]
fn fremder_strom_und_unbekanntes_aendern_nichts() {
    let (mut m, _) = obs(Puppe::default());
    let vorher = m.ansicht().json();
    for e in [
        json!({ "art": "strom", "quelle": "hand", "v": 1, "daten": {} }),
        json!({ "art": "strom", "quelle": "leitung_obs", "v": 2, "daten": {} }),
        json!({ "art": "knopf", "id": "szene:gibtesnicht" }),
        json!({ "art": "neu" }),
        json!({ "art": "halt" }),
    ] {
        ereignis_wie_host(&mut m, e);
        assert_eq!(m.ansicht().json().replace("00:00:00", ""), vorher.replace("00:00:00", ""));
    }
}

#[test]
fn ids_sind_eindeutig_und_stossen_nie_an_ein_werkzeug() {
    fn sammeln(v: &Value, aus: &mut Vec<String>) {
        match v {
            Value::Array(l) => l.iter().for_each(|x| sammeln(x, aus)),
            Value::Object(o) => {
                if let Some(id) = v["id"].as_str() {
                    aus.push(id.into());
                }
                o.values().for_each(|x| sammeln(x, aus));
            }
            _ => {}
        }
    }
    let (mut m, _) = obs(Puppe { live: true, auf: true, ..Default::default() });
    klick(&mut m, "quellen");
    let mut ids = Vec::new();
    sammeln(&m.ansicht().wert(), &mut ids);
    let n = ids.len();
    assert!(n > 15);
    assert!(ids.iter().all(|i| !i.starts_with("obs_") && i.len() <= 200));
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), n);
}

/// Prüft `wert` gegen den Teil von JSON-Schema, den die Schnittstelle benutzt. Unbekannte Felder gelten als Fehler: was
/// das Modul antwortet, muss beschrieben sein.
fn passt(schema: &Value, wert: &Value, ort: &str) {
    let arten: Vec<&str> = match &schema["type"] {
        Value::String(s) => vec![s],
        Value::Array(l) => l.iter().filter_map(Value::as_str).collect(),
        _ => panic!("{ort}: type fehlt"),
    };
    let ok = arten.iter().any(|a| match *a {
        "object" => wert.is_object(),
        "array" => wert.is_array(),
        "string" => wert.is_string(),
        "integer" => wert.is_i64() || wert.is_u64(),
        "number" => wert.is_number(),
        "boolean" => wert.is_boolean(),
        "null" => wert.is_null(),
        a => panic!("{ort}: Art {a}"),
    });
    assert!(ok, "{ort}: {wert} ist nicht {arten:?}");
    if let Some(o) = wert.as_object() {
        for r in schema["required"].as_array().into_iter().flatten().filter_map(Value::as_str) {
            assert!(o.contains_key(r), "{ort}: {r} fehlt");
        }
        for (k, v) in o {
            assert!(schema["properties"].get(k).is_some(), "{ort}: {k} ist nicht beschrieben");
            passt(&schema["properties"][k], v, &format!("{ort}.{k}"));
        }
    }
    for (i, v) in wert.as_array().into_iter().flatten().enumerate() {
        passt(&schema["items"], v, &format!("{ort}[{i}]"));
    }
}

#[test]
fn die_schnittstelle_beschreibt_die_echten_antworten() {
    let s = serde_aus(include_str!("../schnittstellen/obs-1.json"));
    let manifest = serde_aus(include_str!("../jhmod.json"));
    let w = s["werkzeuge"].as_object().unwrap();
    let mut a: Vec<&str> = w.keys().map(String::as_str).collect();
    let mut b: Vec<&str> = manifest["bietet"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    a.sort_unstable();
    b.sort_unstable();
    assert_eq!(a, b);

    let rufe = [
        ("obs_stand", json!({})),
        ("obs_szenen", json!({})),
        ("obs_szene_setzen", json!({ "szene": "Danke" })),
        ("obs_quelle_setzen", json!({ "quelle": "Kamera", "sichtbar": false })),
        ("obs_quelle_setzen", json!({ "quelle": "Mikrofon", "stumm": true, "lautstaerke": 80 })),
        ("obs_aufnahme", json!({ "tat": "start" })),
        ("obs_aufnahme", json!({ "tat": "marke", "text": "Tor" })),
        ("obs_marken", json!({})),
        ("obs_aufnahme", json!({ "tat": "stopp" })),
        ("obs_stream", json!({ "tat": "stopp" })),
        ("obs_stream", json!({ "tat": "start" })),
        ("obs_bewegen", json!({ "quelle": "Kamera", "x": 0.5, "dauer_ms": 200 })),
    ];
    let (mut m, _) = obs(Puppe { live: true, ..Default::default() });
    for (name, args) in rufe {
        passt(&w[name]["eingabe"], &args, &format!("{name}.eingabe"));
        let r = ruf(&mut m, name, args);
        assert_eq!(r["ok"], true, "{name}: {r}");
        passt(&w[name]["ausgabe"], &r, name);
    }
    let (mut m, _) = obs(Puppe { verbunden: false, ..Default::default() });
    passt(&w["obs_stand"]["ausgabe"], &ruf(&mut m, "obs_stand", json!({})), "getrennt");

    // Das Beispiel ist eine echte Antwort des Nachbaus, kein ausgedachter Text. Nach einer Änderung druckt
    // `BEISPIELE=1 cargo test die_schnittstelle -- --nocapture` alle neu.
    let drucken = std::env::var_os("BEISPIELE").is_some();
    for (name, d) in w {
        let (mut m, _) =
            obs(Puppe { live: name == "obs_stream", auf: true, aufnahme_ms: 60_000, ..Default::default() });
        if name == "obs_marken" {
            ruf(&mut m, "obs_aufnahme", json!({ "tat": "marke", "text": "Tor" }));
        }
        if name == "obs_clipper" {
            ruf(&mut m, "obs_aufnahme", json!({ "tat": "stopp" }));
        }
        let echt = ruf(&mut m, name, d["beispiel"]["eingabe"].clone());
        if drucken {
            println!("BEISPIEL {}", json!({ "name": name, "antwort": echt }));
        } else {
            assert_eq!(echt, d["beispiel"]["ausgabe"], "{name}: so antwortet es wirklich:\n{echt}");
        }
    }
}

#[test]
fn ein_schritt_ohne_daten_nennt_kein_leeres_feld() {
    assert_eq!(schritt("StartRecord", Value::Null), json!({ "befehl": "StartRecord" }));
    assert_eq!(schritt("StartRecord", json!({})), json!({ "befehl": "StartRecord" }));
}

#[test]
fn aufnahme_geht_mit_ihren_marken_an_den_clipper() {
    let (mut m, p) = obs(Puppe::default());
    assert_eq!(ruf(&mut m, "obs_clipper", json!({}))["code"], "aufnahme_unbekannt");
    assert!(!m.ansicht().wert().to_string().contains("An den Clipper"));
    for (ms, t) in [(60_000, "Tor"), (90_000, "")] {
        if ms == 60_000 {
            ruf(&mut m, "obs_aufnahme", json!({ "tat": "start" }));
        }
        p.borrow_mut().aufnahme_ms = ms;
        assert_eq!(ruf(&mut m, "obs_aufnahme", json!({ "tat": "marke", "text": t }))["ok"], true);
    }
    ruf(&mut m, "obs_aufnahme", json!({ "tat": "stopp" }));
    ereignis_wie_host(&mut m, json!({ "art": "takt" }));
    let an = knopf_id(&m, "An den Clipper geben");
    let a = klick(&mut m, &an);
    assert!(a.contains("liegt als Projekt im Clipper"), "{a}");
    let marken = json!([{ "ms": 60_000, "text": "Tor" }, { "ms": 90_000, "text": "" }]);
    assert_eq!(p.borrow().clipper_rufe, [json!({ "aufnahme": "r1", "marken": marken })]);

    // Die nächste Aufnahme hat keine Marken und bekommt auch nicht die alten.
    ruf(&mut m, "obs_aufnahme", json!({ "tat": "start" }));
    ruf(&mut m, "obs_aufnahme", json!({ "tat": "stopp" }));
    let v = ruf(&mut m, "obs_clipper", json!({ "titel": "Zwei" }));
    assert_eq!((&v["fertig"], &v["projekt"]), (&json!(true), &json!("spiel")));
    assert_eq!(p.borrow().clipper_rufe[1], json!({ "aufnahme": "r2", "titel": "Zwei", "marken": [] }));
    // Die erste ist über ihren Namen weiter da, mit ihren Marken.
    ruf(&mut m, "obs_clipper", json!({ "aufnahme": "Aufnahme 1.mkv" }));
    assert_eq!(p.borrow().clipper_rufe[2]["marken"], marken);
    let v = ruf(&mut m, "obs_clipper", json!({ "aufnahme": "fremd.mkv" }));
    assert!(v["next"].as_str().unwrap().contains("Aufnahme 2.mkv"), "{v}");
}

#[test]
fn datei_kommt_spaeter_oder_gar_nicht() {
    let (mut m, p) = obs(Puppe { auf: true, aufnahme_ms: 5_000, ..Default::default() });
    ruf(&mut m, "obs_aufnahme", json!({ "tat": "marke" }));
    // OBS meldet erst das Ende, dann die Datei.
    p.borrow_mut().auf = false;
    ereignis_wie_host(&mut m, json!({ "art": "takt" }));
    p.borrow_mut().fertig = vec![("A.mkv".into(), "nein")];
    ereignis_wie_host(&mut m, json!({ "art": "takt" }));
    ruf(&mut m, "obs_clipper", json!({}));
    assert_eq!(p.borrow().clipper_rufe[0]["marken"][0]["ms"], 5_000);
    // Hier nennt sie niemand, und die nächste Aufnahme beginnt: deren Datei erbt die Marke nicht.
    p.borrow_mut().auf = true;
    ruf(&mut m, "obs_aufnahme", json!({ "tat": "marke" }));
    for auf in [false, true, false] {
        p.borrow_mut().auf = auf;
        ereignis_wie_host(&mut m, json!({ "art": "takt" }));
    }
    p.borrow_mut().fertig.insert(0, ("C.mkv".into(), "nein"));
    ruf(&mut m, "obs_clipper", json!({}));
    assert_eq!(p.borrow().clipper_rufe[1]["marken"], json!([]));
}

#[test]
fn clipper_sagt_was_fehlt() {
    let da = || vec![("A.mkv".to_string(), "nein")];
    let (mut m, p) = obs(Puppe { fertig: da(), ..Default::default() });
    p.borrow_mut().clipper = json!({ "ok": true, "ergebnis": { "zustand": "laeuft" } });
    assert!(klick(&mut m, "clipper").contains("wird gerade in den Clipper gelegt"));
    p.borrow_mut().clipper = json!({ "ok": false, "code": "clipper_werk_fehlt", "message": "Der Clipper fehlt.", "next": "Ein Mensch installiert ihn." });
    assert!(klick(&mut m, "clipper").contains("Der Clipper fehlt. Ein Mensch installiert ihn."));
    p.borrow_mut().clipper = json!({ "ok": true, "ergebnis": { "zustand": "fertig", "projekt": "a", "kandidaten": 0,
        "marken_fehler": { "code": "x", "message": "Kein Recht.", "next": "Ein Mensch gibt es." } } });
    assert!(klick(&mut m, "clipper").contains("ohne deine Marken: Kein Recht."));
    for (stand, satz) in [("laeuft", "Wird in den Clipper gelegt: A.mkv"), ("fertig", "Im Clipper: A.mkv")] {
        p.borrow_mut().fertig[0].1 = stand;
        ereignis_wie_host(&mut m, json!({ "art": "takt" }));
        let a = m.ansicht().wert().to_string();
        assert!(a.contains(satz) && !a.contains("An den Clipper geben"), "{a}");
    }
}

#[test]
fn bahn_endet_immer_am_alten_platz() {
    let (mut m, p) = obs(Puppe::default());
    let vorher = p.borrow().lage.clone();
    let bahn = json!([{ "bei": 0 }, { "bei": 0.4, "x": 0.1, "y": -0.05, "drehung": 8, "mass": 0.2 },
        { "bei": 0.7, "x": 0.1, "y": -0.05, "drehung": 8, "mass": 0.2 }, { "bei": 1 }]);
    let a = ruf(&mut m, "obs_bewegen", json!({ "quelle": "Kamera", "bahn": bahn, "dauer_ms": 1000 }));
    assert_eq!((&a["ok"], &a["dauer_ms"]), (&json!(true), &json!(1000)), "{a}");
    for (k, v) in vorher.as_object().unwrap() {
        let neu = &p.borrow().lage[k];
        let gleich = match (v.as_f64(), neu.as_f64()) {
            (Some(x), Some(y)) => (x - y).abs() < 0.01,
            _ => v == neu,
        };
        assert!(gleich, "{k}: {v} {neu}");
    }
    for falsch in [
        json!([{ "bei": 0 }, { "bei": 1, "x": 0.1 }]),
        json!([{ "bei": 0 }, { "bei": 1 }]),
        json!([{ "bei": 0 }, { "bei": 0.5, "x": 3 }, { "bei": 1 }]),
        json!([{ "bei": 0 }, { "bei": 0.6, "x": 0.1 }, { "bei": 0.4, "x": 0.2 }, { "bei": 1 }]),
        json!([]),
        json!("weit"),
    ] {
        let a = ruf(&mut m, "obs_bewegen", json!({ "quelle": "Kamera", "bahn": falsch }));
        assert_eq!(a["code"], "angabe_ungueltig", "{falsch}");
    }
    let b = json!([{ "bei": 0 }, { "bei": 0.5, "y": 0.1 }, { "bei": 1 }]);
    let a = ruf(&mut m, "obs_bewegen", json!({ "quelle": "Kamera", "bahn": b.clone(), "x": 0.5 }));
    assert_eq!(a["code"], "angabe_ungueltig");
    assert_eq!(ruf(&mut m, "obs_bewegen", json!({ "quelle": "Hintergrund", "bahn": b }))["code"], "quelle_gesperrt");
}

#[test]
fn jede_bahn_passt_in_die_grenzen() {
    let g = Grenzen::laden();
    let lage = Lage::aus(&Puppe::default().lage).unwrap();
    let n = g.bahn_punkte_max;
    let viele: Vec<Value> = (0..n)
        .map(|i| {
            let x = if i == 0 || i == n - 1 { 0.0 } else { 0.1 * (i % 3) as f64 };
            json!({ "bei": i as f64 / (n - 1) as f64, "x": x, "mass": x, "drehung": x })
        })
        .collect();
    let halt = json!([{ "bei": 0 }, { "bei": 0.2, "x": 0.3 }, { "bei": 0.8, "x": 0.3 }, { "bei": 1 }]);
    for roh in [json!(viele), halt] {
        let bahn = crate::bewegung::bahn_lesen(&g, &roh).unwrap();
        for bilder in [24.0, 60.0, 240.0] {
            for ms in [0, 40, 900, 5000] {
                for szene in ["S", &"ä".repeat(1500)] {
                    let l = Leinwand { breite: 1920.0, hoehe: 1080.0, bilder };
                    let p = crate::bewegung::planen_bahn(&g, &l, &Wen { szene, kennung: 7, lage: &lage }, &bahn, ms);
                    assert!(p.schritte.len() <= 64);
                    if szene == "S" {
                        assert!(json!({ "schritte": p.schritte, "bildgenau": true }).to_string().len() <= 16384);
                    }
                    let warten: u64 = p.schritte.iter().filter_map(|s| s["daten"]["sleepFrames"].as_u64()).sum();
                    assert!((1..=300).contains(&warten), "{warten}");
                    assert!(p.schritte.iter().all(|s| s["daten"]["sleepFrames"] != 0));
                    let letzte = &p.schritte[p.schritte.len() - 2]["daten"]["sceneItemTransform"];
                    assert_eq!(letzte["positionX"], Puppe::default().lage["positionX"].as_f64().unwrap());
                }
            }
        }
    }
}

/// Das Manifest zeigt der Host an, Cargo.toml baut: Beide müssen dieselbe Fassung nennen.
#[test]
fn manifest_und_cargo_nennen_dieselbe_fassung() {
    let manifest = serde_aus(include_str!("../jhmod.json"));
    assert_eq!(manifest["fassung"], env!("CARGO_PKG_VERSION"));
}

#[test]
fn abgewiesene_marke_behaelt_ihren_text() {
    let (mut m, p) = obs(Puppe { auf: true, aufnahme_ms: 5_000, ungewiss: true, ..Default::default() });
    let setzen = |m: &mut Obs, t: &str| {
        ereignis_wie_host(m, json!({ "art": "formular", "id": "marke", "knopf": "setzen", "werte": { "text": t } }))
            .to_string()
    };
    assert!(setzen(&mut m, "Tor in der 90.").contains("\"wert\":\"Tor in der 90.\""));
    let t = ereignis_wie_host(&mut m, json!({ "art": "takt" })).to_string();
    assert!(t.contains("\"wert\":\"Tor in der 90.\""), "auch der Takt lässt den Text stehen");
    // Gelungen: das Feld ist wieder frei für die nächste Marke.
    p.borrow_mut().ungewiss = false;
    let t = setzen(&mut m, "Tor in der 90.");
    assert!(t.contains("Marke gesetzt.") && !t.contains("\"wert\":\"Tor in der 90.\""), "{t}");
    // Der Text gehört zu dieser Aufnahme, nicht zur nächsten.
    p.borrow_mut().ungewiss = true;
    setzen(&mut m, "Alt");
    (p.borrow_mut().ungewiss, p.borrow_mut().auf) = (false, false);
    ereignis_wie_host(&mut m, json!({ "art": "takt" }));
    p.borrow_mut().auf = true;
    let t = ereignis_wie_host(&mut m, json!({ "art": "takt" })).to_string();
    assert!(t.contains("Marke setzen") && !t.contains("\"wert\":\"Alt\""), "{t}");
}

#[test]
fn reisst_die_verbindung_beim_klick_steht_die_antwort_da() {
    let (mut m, p) = obs(Puppe { ungewiss: true, ..Default::default() });
    let q = p.clone();
    ersatz::setzen(move |name, args| match name {
        "kern_leitung_obs_stand" => json!({ "ok": true, "ergebnis": q.borrow().stand() }),
        _ => {
            let a = q.borrow_mut().senden(args);
            q.borrow_mut().verbunden = false;
            a
        }
    });
    let id = knopf_id(&m, "Aufnahme starten");
    let t = klick(&mut m, &id);
    assert!(t.contains("OBS ist nicht verbunden") && t.contains("ob der Befehl ankam, ist unbekannt"), "{t}");
}

#[test]
fn ein_klick_ins_leere_sagt_es_und_alte_erfolge_bleiben_weg() {
    let (mut m, p) = obs(Puppe::default());
    let id = knopf_id(&m, "Danke");
    p.borrow_mut().verbunden = false;
    let t = klick(&mut m, &id);
    assert!(t.contains("Ob dein letzter Klick noch ankam, ist unsicher."), "{t}");

    // „läuft“ von vorhin gilt nach einem Abriss nicht mehr.
    let (mut m, p) = obs(Puppe::default());
    let id = knopf_id(&m, "Danke");
    assert!(klick(&mut m, &id).contains("Szene „Danke“ läuft."));
    p.borrow_mut().verbunden = false;
    let t = ereignis_wie_host(&mut m, json!({ "art": "takt" })).to_string();
    assert!(t.contains("OBS ist nicht verbunden") && !t.contains("läuft."), "{t}");
}
