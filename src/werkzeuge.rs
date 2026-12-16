//! Was das Modul einer KI, Abläufen und anderen Modulen anbietet (`bietet`).
//!
//! Jeder Ruf liest den Stand frisch, denn er läuft getrennt von der Ansicht. Jede Antwort trägt den Stand **nach** der
//! Handlung, so wie OBS ihn meldet, nie die Absicht.

use jhmod_modul::{json, Value};

use crate::bewegung::{bahn_lesen, planen, planen_bahn, Art, Lage, Leinwand, Platz, Wen};
use crate::leitung::{
    an_clipper, live_bitten, nein, quellen, quellen_aus, schritt, senden, zahl, Grenzen, Nein, Quelle, Stand,
};
use crate::marken::{Buch, Marke};

/// Verarbeitet einen Ruf: Name und Argumente hinein, `{ok:…}` heraus.
pub fn rufen(g: &Grenzen, name: &str, args: &Value) -> Value {
    let r = match name {
        "obs_stand" => stand(),
        "obs_szenen" => szenen(g, args),
        "obs_marken" => Ok(marken(g, args)),
        "obs_szene_setzen" => szene_setzen(args),
        "obs_quelle_setzen" => quelle_setzen(args),
        "obs_aufnahme" => aufnahme(g, args),
        "obs_clipper" => clipper(args),
        "obs_stream" => stream(g, args),
        "obs_bewegen" => bewegen(g, args),
        _ => Err(nein("werkzeug_unbekannt", "Dieses Werkzeug bietet das Modul nicht an.", "")),
    };
    r.unwrap_or_else(|n| n.wert())
}

/// Der Stand, aber nur wenn OBS verbunden ist.
fn verbunden() -> Result<Stand, Nein> {
    let s = Stand::lesen()?;
    Buch::beobachten(&s);
    match s.getrennt() {
        Some(n) => Err(n),
        None => Ok(s),
    }
}

fn mit_stand(mut v: Value, s: &Stand) -> Value {
    Buch::beobachten(s);
    v["ok"] = json!(true);
    v["stand"] = s.wert();
    v
}

/// Ein Text aus den Argumenten; leer zählt als nicht da.
fn text<'a>(args: &'a Value, k: &str) -> Option<&'a str> {
    args[k].as_str().map(str::trim).filter(|t| !t.is_empty())
}

fn angabe(message: impl Into<String>) -> Nein {
    nein("angabe_ungueltig", message, "Die Angaben stehen in der Beschreibung des Werkzeugs.")
}

/// Sucht einen Namen: genau, sonst ohne Groß- und Kleinschreibung, wenn es nur einen solchen gibt.
fn finden<'a, T>(liste: &'a [T], name: impl Fn(&T) -> &str, gesucht: &str) -> Vec<&'a T> {
    let genau: Vec<&T> = liste.iter().filter(|e| name(e) == gesucht).collect();
    if !genau.is_empty() {
        return genau;
    }
    let klein = gesucht.to_lowercase();
    let aehnlich: Vec<&T> = liste.iter().filter(|e| name(e).to_lowercase() == klein).collect();
    match aehnlich.first() {
        Some(erster) if aehnlich.iter().all(|e| name(e) == name(erster)) => aehnlich,
        _ => Vec::new(),
    }
}

/// Name der Szene aus den Argumenten oder die laufende.
fn szene_aus(s: &Stand, args: &Value) -> Result<String, Nein> {
    match text(args, "szene") {
        None => s.szene().ok_or_else(|| {
            nein(
                "szene_unbekannt",
                "OBS nennt gerade keine laufende Szene.",
                "Den Namen der Szene mitgeben, siehe obs_szenen.",
            )
        }),
        Some(n) => {
            let da = s.szenen();
            match finden(&da, |x| x.as_str(), n).first() {
                Some(x) => Ok((*x).clone()),
                // Nennt OBS wegen der Größe keine Liste, entscheidet OBS selbst.
                None if da.is_empty() => Ok(n.to_string()),
                None => Err(nein(
                    "szene_unbekannt",
                    format!("Die Szene „{n}“ gibt es nicht."),
                    format!("Es gibt: {}.", da.join(", ")),
                )),
            }
        }
    }
}

fn quelle_aus(l: &[Quelle], szene: &str, args: &Value) -> Result<Quelle, Nein> {
    let namen = || l.iter().map(|q| format!("{} ({})", q.name, q.kennung)).collect::<Vec<_>>().join(", ");
    let fehlt = |was: String| {
        let next =
            if l.is_empty() { "Die Szene hat keine Quellen.".to_string() } else { format!("Es gibt: {}.", namen()) };
        nein("quelle_unbekannt", format!("{was} gibt es in der Szene „{szene}“ nicht."), next)
    };
    if let Some(k) = args["kennung"].as_i64() {
        return l
            .iter()
            .find(|q| q.kennung == k)
            .cloned()
            .ok_or_else(|| fehlt(format!("Die Quelle mit der Kennung {k}")));
    }
    let n = text(args, "quelle").ok_or_else(|| angabe("Es fehlt, welche Quelle gemeint ist: quelle oder kennung."))?;
    match finden(l, |q| q.name.as_str(), n)[..] {
        [] => Err(fehlt(format!("Die Quelle „{n}“"))),
        [q] => Ok(q.clone()),
        ref viele => Err(nein(
            "quelle_mehrfach",
            format!("„{n}“ kommt in der Szene „{szene}“ {} Mal vor.", viele.len()),
            format!(
                "Mit kennung wählen: {}.",
                viele.iter().map(|q| q.kennung.to_string()).collect::<Vec<_>>().join(", ")
            ),
        )),
    }
}

fn stand() -> Result<Value, Nein> {
    let s = Stand::lesen()?;
    Ok(mit_stand(json!({}), &s))
}

fn szenen(g: &Grenzen, args: &Value) -> Result<Value, Nein> {
    let mut s = verbunden()?;
    let namen = match text(args, "szene") {
        Some(_) => vec![szene_aus(&s, args)?],
        None => s.szenen(),
    };
    let mut aus = Vec::new();
    for (i, n) in namen.iter().enumerate() {
        // Eine Szene je Ruf: alle zusammen können größer sein als eine Antwort des Hosts.
        let q = if i < g.szenen_mit_quellen {
            let (l, leinwand, neu) = quellen(n)?;
            s = neu;
            json!(l.iter().map(|q| q.mit_platz(leinwand.as_ref())).collect::<Vec<_>>())
        } else {
            Value::Null
        };
        aus.push(json!({ "name": n, "quellen": q }));
    }
    Ok(mit_stand(json!({ "szenen": aus }), &s))
}

fn marken(g: &Grenzen, args: &Value) -> Value {
    let nach = args["nach"].as_u64().unwrap_or(0);
    let b = Buch::laden();
    let l: Vec<&Marke> = b.liste.iter().filter(|m| m.id > nach).take(g.marken_ausgabe).collect();
    json!({ "ok": true, "marken": l.iter().map(|m| m.wert()).collect::<Vec<_>>(),
        "nach": l.last().map_or(nach, |m| m.id), "letzte": b.liste.last().map_or(0, |m| m.id) })
}

fn szene_setzen(args: &Value) -> Result<Value, Nein> {
    if text(args, "szene").is_none() {
        return Err(angabe("Es fehlt, welche Szene gemeint ist."));
    }
    let befehl = match text(args, "ziel").unwrap_or("programm") {
        "programm" => "SetCurrentProgramScene",
        "vorschau" => "SetCurrentPreviewScene",
        z => return Err(angabe(format!("Das Ziel „{z}“ gibt es nicht, nur programm und vorschau."))),
    };
    let szene = szene_aus(&verbunden()?, args)?;
    let (_, s) = senden(vec![schritt(befehl, json!({ "sceneName": szene }))], false)?;
    Ok(mit_stand(json!({}), &s))
}

/// Lautstärke 0 bis 100 in den Faktor von OBS. 100 ist 0 dB; lauter macht das Modul nie. Hören ist nicht linear, daher hoch 3.
fn lautstaerke(args: &Value) -> Result<Option<f64>, Nein> {
    match &args["lautstaerke"] {
        Value::Null => Ok(None),
        v => v
            .as_f64()
            .filter(|p| (0.0..=100.0).contains(p))
            .map(|p| Some(((p / 100.0).powi(3) * 1e6).round() / 1e6))
            .ok_or_else(|| angabe("lautstaerke ist eine Zahl von 0 bis 100.")),
    }
}

fn ja_nein(args: &Value, k: &str) -> Result<Option<bool>, Nein> {
    match &args[k] {
        Value::Null => Ok(None),
        v => v.as_bool().map(Some).ok_or_else(|| angabe(format!("{k} ist true oder false."))),
    }
}

fn quelle_setzen(args: &Value) -> Result<Value, Nein> {
    let (sichtbar, stumm, laut) = (ja_nein(args, "sichtbar")?, ja_nein(args, "stumm")?, lautstaerke(args)?);
    if sichtbar.is_none() && stumm.is_none() && laut.is_none() {
        return Err(angabe("Es fehlt, was geändert werden soll: sichtbar, stumm oder lautstaerke."));
    }
    let s = verbunden()?;
    let mut schritte = Vec::new();
    let mut name = text(args, "quelle").map(str::to_string);
    let mut ort = None;
    // Ein Ton wie „Mikrofon“ gehört oft zu keiner Szene. In die Szene geht es nur, wenn die Quelle dort gemeint ist.
    if sichtbar.is_some() || name.is_none() {
        let szene = szene_aus(&s, args)?;
        let (l, ..) = quellen(&szene)?;
        let q = quelle_aus(&l, &szene, args)?;
        if let Some(an) = sichtbar {
            schritte.push(schritt(
                "SetSceneItemEnabled",
                json!({ "sceneName": szene, "sceneItemId": q.kennung, "sceneItemEnabled": an }),
            ));
        }
        name = Some(q.name);
        ort = Some((szene, q.kennung));
    } else if let Some(n) = &name {
        let ton = s.ton();
        if let Some((genau, _)) = finden(&ton, |(x, _)| x.as_str(), n).first() {
            name = Some(genau.clone());
        }
    }
    let name = name.unwrap_or_default();
    if let Some(v) = stumm {
        schritte.push(schritt("SetInputMute", json!({ "inputName": name, "inputMuted": v })));
    }
    if let Some(v) = laut {
        schritte.push(schritt("SetInputVolume", json!({ "inputName": name, "inputVolumeMul": v })));
    }
    if let Some((szene, _)) = &ort {
        schritte.push(schritt("GetSceneItemList", json!({ "sceneName": szene })));
    }
    let (d, s) = senden(schritte, false)?;
    let quelle = ort.and_then(|(_, k)| quellen_aus(d.last()?).into_iter().find(|q| q.kennung == k));
    Ok(mit_stand(json!({ "name": name, "quelle": quelle.map(|q| q.wert()) }), &s))
}

/// OBS meldet Start und Stopp erst einige Bilder später. Wartet darauf, aber nie lange; `false`: noch nicht gemeldet.
fn bestaetigen(g: &Grenzen, mut s: Stand, fertig: impl Fn(&Stand) -> bool) -> (bool, Stand) {
    for _ in 0..g.bestaetigen_versuche {
        if fertig(&s) {
            return (true, s);
        }
        match senden(vec![schritt("Sleep", json!({ "sleepFrames": g.bestaetigen_bilder }))], true) {
            Ok((_, neu)) => s = neu,
            // Die Handlung selbst ist durch. Ein Fehler beim Nachsehen macht sie nicht ungeschehen.
            Err(_) => return (false, s),
        }
    }
    (fertig(&s), s)
}

fn aufnahme(g: &Grenzen, args: &Value) -> Result<Value, Nein> {
    let tat = text(args, "tat").unwrap_or_default();
    match tat {
        "start" | "stopp" => {
            let an = tat == "start";
            let s = verbunden()?;
            // Schon so, wie gewünscht: das ist kein Fehler.
            if s.nimmt_auf() == Some(an) {
                return Ok(mit_stand(json!({ "bestaetigt": true, "geaendert": false }), &s));
            }
            let (_, s) = senden(vec![schritt(if an { "StartRecord" } else { "StopRecord" }, Value::Null)], false)?;
            let (ja, s) = bestaetigen(g, s, |s| s.nimmt_auf() == Some(an));
            Ok(mit_stand(json!({ "bestaetigt": ja, "geaendert": true }), &s))
        }
        "marke" => {
            verbunden()?;
            // Der gemerkte Stand ist bis zu ein paar Sekunden alt. Für eine Marke zählt die Stelle jetzt, also frisch fragen.
            let (d, s) = senden(vec![schritt("GetRecordStatus", Value::Null)], false)?;
            let ms = d.first().map_or(0, |v| zahl(&v["outputDuration"]));
            let m = Buch::setzen(g, &s, ms, text(args, "text").unwrap_or_default())?;
            // Zusätzlich ein Kapitel in der Datei. Das geht nur bei Hybrid MP4, die eigene Marke steht schon.
            let name = if m.text.is_empty() { format!("Marke {}", m.id) } else { m.text.clone() };
            let (kapitel, s) = match senden(vec![schritt("CreateRecordChapter", json!({ "chapterName": name }))], false)
            {
                Ok((_, neu)) => (true, neu),
                Err(_) => (false, s),
            };
            Ok(mit_stand(json!({ "marke": m.wert(), "kapitel": kapitel }), &s))
        }
        "wiederholung" => {
            verbunden()?;
            let (_, s) = senden(vec![schritt("SaveReplayBuffer", Value::Null)], false)?;
            Ok(mit_stand(json!({}), &s))
        }
        _ => Err(angabe("tat ist start, stopp, marke oder wiederholung.")),
    }
}

/// Braucht kein laufendes OBS: die Aufnahme liegt schon auf der Platte. Der Host kennt sie trotzdem nur aus dem Stand.
fn clipper(args: &Value) -> Result<Value, Nein> {
    let s = verbunden()?;
    let da = s.aufnahmen();
    let gesucht = text(args, "aufnahme");
    let a = match gesucht {
        Some(n) => da.iter().find(|a| a.name == n),
        None => da.first(),
    };
    let a = a.ok_or_else(|| {
        let namen: Vec<&str> = da.iter().map(|a| a.name.as_str()).collect();
        nein(
            "aufnahme_unbekannt",
            if gesucht.is_some() { "Diese Aufnahme gibt es nicht." } else { "Es gibt noch keine fertige Aufnahme." },
            match namen.is_empty() {
                true => {
                    "Zuerst eine Aufnahme starten und beenden. Ältere legt ein Mensch selbst in den Clipper.".into()
                }
                false => format!("Vorhanden: {}.", namen.join(", ")),
            },
        )
    })?;
    let b = Buch::laden();
    let marken: Vec<Value> = b.zu_datei(&a.name).map(|m| json!({ "ms": m.ms, "text": m.text })).collect();
    let mut ruf = json!({ "aufnahme": a.kennung, "marken": marken });
    if let Some(t) = text(args, "titel") {
        ruf["titel"] = json!(t);
    }
    let v = an_clipper(&ruf)?;
    // Das Projekt steht auch dann, wenn nur die Marken nicht ankamen. Der Grund gehört trotzdem gesagt.
    let f = &v["marken_fehler"];
    Ok(json!({ "ok": true, "fertig": v["zustand"] == "fertig", "aufnahme": a.name, "projekt": v["projekt"].as_str(),
        "stellen": zahl(&v["kandidaten"]),
        "marken_fehler": f["message"].as_str().map(|m| format!("{m} {}", f["next"].as_str().unwrap_or_default())) }))
}

fn stream(g: &Grenzen, args: &Value) -> Result<Value, Nein> {
    let an = match text(args, "tat").unwrap_or_default() {
        "start" => true,
        "stopp" => false,
        _ => return Err(angabe("tat ist start oder stopp.")),
    };
    let s = verbunden()?;
    if s.live() == Some(an) {
        return Ok(mit_stand(json!({ "bestaetigt": true, "geaendert": false }), &s));
    }
    if an {
        // Über den Start entscheidet ein Mensch am Host, und das dauert. Darauf wartet hier niemand.
        let (pruefung, s) = live_bitten()?;
        let laeuft = s.live() == Some(true);
        let gefragt = pruefung.is_some();
        return Ok(mit_stand(
            json!({ "bestaetigt": laeuft, "geaendert": false, "gefragt": gefragt, "pruefung": pruefung }),
            &s,
        ));
    }
    let (_, s) = senden(vec![schritt("StopStream", Value::Null)], false)?;
    let (ja, s) = bestaetigen(g, s, |s| s.live() == Some(false) && !s.stream_neu());
    Ok(mit_stand(json!({ "bestaetigt": ja, "geaendert": true }), &s))
}

fn bewegen(g: &Grenzen, args: &Value) -> Result<Value, Nein> {
    let zahl = |k: &str, von: f64, bis: f64| match &args[k] {
        Value::Null => Ok(None),
        v => v
            .as_f64()
            .filter(|z| (von..=bis).contains(z))
            .map(Some)
            .ok_or_else(|| angabe(format!("{k} ist eine Zahl von {von} bis {bis}."))),
    };
    let (x, y) = (zahl("x", -1.0, 2.0)?, zahl("y", -1.0, 2.0)?);
    let (breite, drehung) = (zahl("breite", 0.01, 4.0)?, zahl("drehung", -360.0, 360.0)?);
    let ms = zahl("dauer_ms", 0.0, g.dauer_max_ms as f64)?.map_or(g.dauer_vorgabe_ms, |z| z as u64);
    let art = text(args, "art").unwrap_or("sanft");
    let art = Art::aus(art).ok_or_else(|| angabe("art ist sanft, gerade oder huepfen."))?;
    let bahn = match &args["bahn"] {
        Value::Null => None,
        v => {
            if x.or(y).or(breite).or(drehung).is_some() || text(args, "art").is_some() {
                return Err(angabe("bahn geht nicht zusammen mit x, y, breite, drehung oder art."));
            }
            let punkte = bahn_lesen(g, v).ok_or_else(|| {
                angabe(format!(
                    "bahn ist eine Liste von 2 bis {} Punkten mit steigendem bei; der erste (bei 0) und der letzte (bei 1) stehen am Platz der Quelle.",
                    g.bahn_punkte_max
                ))
            })?;
            Some(punkte)
        }
    };
    if bahn.is_none() && x.is_none() && y.is_none() && breite.is_none() && drehung.is_none() && art != Art::Huepfen {
        return Err(angabe("Es fehlt, wohin: x, y, breite oder drehung."));
    }
    let s = verbunden()?;
    let szene = szene_aus(&s, args)?;
    let (d, _) = senden(
        vec![schritt("GetVideoSettings", Value::Null), schritt("GetSceneItemList", json!({ "sceneName": szene }))],
        false,
    )?;
    let leer = Value::Null;
    let l = quellen_aus(d.get(1).unwrap_or(&leer));
    let q = quelle_aus(&l, &szene, args)?;
    if q.gesperrt {
        return Err(nein(
            "quelle_gesperrt",
            format!("„{}“ ist in OBS mit dem Schloss festgestellt.", q.name),
            "Ein Mensch öffnet das Schloss in OBS, wenn sie sich bewegen soll.",
        ));
    }
    let unlesbar = || {
        nein(
            "platz_unlesbar",
            "OBS nennt den Platz dieser Quelle nicht.",
            "Nachsehen, ob die Quelle in OBS ein Bild hat.",
        )
    };
    let leinwand = Leinwand::aus(d.first().unwrap_or(&leer)).ok_or_else(unlesbar)?;
    let lage = Lage::aus(&q.lage).ok_or_else(unlesbar)?;
    let jetzt = lage.platz();
    let faktor = match breite {
        None => 1.0,
        Some(_) if lage.breite.abs() < 1.0 => return Err(unlesbar()),
        Some(b) => b * leinwand.breite / lage.breite.abs(),
    };
    let ziel = Platz {
        x: x.map_or(jetzt.x, |a| a * leinwand.breite),
        y: y.map_or(jetzt.y, |a| a * leinwand.hoehe),
        faktor,
        drehung: drehung.unwrap_or(jetzt.drehung),
    };
    let wen = Wen { szene: &szene, kennung: q.kennung, lage: &lage };
    let plan = match &bahn {
        Some(b) => planen_bahn(g, &leinwand, &wen, b, ms),
        None => planen(g, &leinwand, &wen, &ziel, art, ms),
    };
    let (d, s) = senden(plan.schritte, true)?;
    let platz = d.last().and_then(|v| Lage::aus(&v["sceneItemTransform"])).map(|l| {
        let p = l.platz();
        let r = |v: f64| (v * 1e4).round() / 1e4;
        json!({ "x": r(p.x / leinwand.breite), "y": r(p.y / leinwand.hoehe),
            "breite": r(l.breite.abs() / leinwand.breite), "drehung": p.drehung })
    });
    Ok(mit_stand(json!({ "name": q.name, "kennung": q.kennung, "dauer_ms": plan.dauer_ms, "platz": platz }), &s))
}
