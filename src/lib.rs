//! OBS Studio steuern: Szenen, Quellen, Ton, Aufnahme und Stream im Blick, für Mensch und KI.
//!
//! Das Modul hat kein Netz. Es ruft zwei Werkzeuge des Hosts: den Stand lesen und erlaubte Befehle schicken. Adresse,
//! Passwort, Stream-Schlüssel und Dateipfade sieht es nie. Ein Mensch gibt die Fähigkeit `leitung_obs` frei, vorher weist
//! der Host jeden Ruf ab, und das Modul zeigt dessen Satz.

mod bewegung;
mod leitung;
mod marken;
#[cfg(test)]
mod tests;
mod werkzeuge;

use jhmod_modul::ansicht::{feld, formular, gruppe, knopf, marke, text, Ansicht, Feldtyp, Kachel, Knopf, Ton};
use jhmod_modul::strom::Strom;
use jhmod_modul::{angebot, jhmod_ki, jhmod_modul, json, Ereignis, Modul, Value};

use leitung::{quellen, Grenzen, Nein, Quelle, Stand};
use marken::{uhr, Buch};

pub struct Obs {
    g: Grenzen,
    stand: Option<Stand>,
    /// Was der Host beim Lesen des Standes abwies, etwa eine fehlende Freigabe.
    abgewiesen: Option<Nein>,
    /// Beim letzten bekannten Stand lief ein Stream oder eine Aufnahme.
    lief: (bool, bool),
    meldung: Option<(Ton, String)>,
    /// So viele Takte bleibt die Meldung noch stehen. Danach sagt nur noch der Stand, was gilt.
    meldung_takte: u64,
    /// Text einer abgewiesenen Marke. Er steht wieder im Feld, solange dieselbe Aufnahme läuft.
    marke_text: String,
    quellen_offen: bool,
    /// Quellen der laufenden Szene mit deren Namen.
    quellen: Option<(String, Vec<Quelle>)>,
    buch: Buch,
}

/// Kurze feste ID für einen Namen aus OBS. Namen können länger sein als eine ID und sich ähneln.
fn id(art: &str, name: &str) -> String {
    let h = name.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3));
    format!("{art}:{h:016x}")
}

fn kurz(t: &str) -> String {
    match t.chars().count() > 60 {
        true => format!("{}…", t.chars().take(59).collect::<String>()),
        false => t.to_string(),
    }
}

impl Obs {
    pub fn neu() -> Self {
        Self {
            g: Grenzen::laden(),
            stand: None,
            abgewiesen: None,
            lief: (false, false),
            meldung: None,
            meldung_takte: 0,
            marke_text: String::new(),
            quellen_offen: false,
            quellen: None,
            buch: Buch::default(),
        }
    }

    fn setzen(&mut self, s: Stand) {
        self.abgewiesen = None;
        Buch::beobachten(&s);
        if s.verbunden {
            self.lief = (s.live().unwrap_or(self.lief.0), s.nimmt_auf().unwrap_or(self.lief.1));
            if s.nimmt_auf() == Some(false) {
                self.marke_text.clear();
            }
        }
        self.stand = Some(s);
    }

    fn auffrischen(&mut self) {
        match Stand::lesen() {
            Ok(s) => self.setzen(s),
            Err(n) => {
                self.stand = None;
                self.abgewiesen = Some(n);
            }
        }
        self.quellen_laden();
    }

    fn quellen_laden(&mut self) {
        let szene = self.stand.as_ref().filter(|s| s.verbunden).and_then(Stand::szene);
        self.quellen = match (self.quellen_offen, szene) {
            (true, Some(n)) => quellen(&n).ok().map(|(l, ..)| (n, l)),
            _ => None,
        };
    }

    fn tun(&mut self, werkzeug: &str, args: Value, gelungen: &str) {
        self.versuchen(werkzeug, args, gelungen);
    }

    /// Ein Klick geht denselben Weg wie ein Ruf der KI. Sagt, ob er gelang.
    fn versuchen(&mut self, werkzeug: &str, args: Value, gelungen: &str) -> bool {
        let a = werkzeuge::rufen(&self.g, werkzeug, &args);
        self.meldung = Some(if a["ok"] == true && a["fertig"] == false {
            (Ton::Info, "Die Aufnahme wird gerade in den Clipper gelegt. Das kann bei langen Aufnahmen dauern.".into())
        } else if a["gefragt"] == true {
            (Ton::Info, "Bestätige im Fenster, das jetzt aufgeht, dass du live gehen willst.".into())
        } else if let (true, Some(f)) = (a["ok"] == true, a["marken_fehler"].as_str()) {
            (Ton::Warnung, format!("Die Aufnahme liegt im Clipper, aber ohne deine Marken: {f}"))
        } else if a["ok"] == true {
            match a["bestaetigt"] == false {
                true => (
                    Ton::Warnung,
                    "OBS hat es angenommen, aber noch nicht gemeldet. Der Stand oben zeigt, was gilt.".into(),
                ),
                false => (Ton::Ok, gelungen.to_string()),
            }
        } else {
            let t = |k: &str| a[k].as_str().unwrap_or_default().to_string();
            (Ton::Warnung, Nein { code: t("code"), message: t("message"), next: t("next") }.satz())
        });
        self.meldung_takte = self.g.meldung_takte;
        self.auffrischen();
        a["ok"] == true
    }

    fn knopf(&mut self, id_: &str) {
        let Some(s) = self.stand.clone() else { return };
        match id_ {
            "aufnahme:start" => self.tun("obs_aufnahme", json!({ "tat": "start" }), "Die Aufnahme läuft."),
            "aufnahme:stopp" => self.tun(
                "obs_aufnahme",
                json!({ "tat": "stopp" }),
                "Die Aufnahme ist beendet und liegt im Ordner, der in OBS eingestellt ist.",
            ),
            "clipper" => self.tun(
                "obs_clipper",
                json!({}),
                "Die Aufnahme liegt als Projekt im Clipper. Deine Marken stehen dort als Vorschläge.",
            ),
            "wiederholung" => {
                self.tun("obs_aufnahme", json!({ "tat": "wiederholung" }), "Die letzten Sekunden sind gesichert.")
            }
            "stream:start" => self.tun("obs_stream", json!({ "tat": "start" }), "Der Stream läuft schon."),
            "stream:stopp" => self.tun("obs_stream", json!({ "tat": "stopp" }), "Der Stream ist beendet."),
            _ if id_.starts_with("szene:") => {
                if let Some(n) = s.szenen().into_iter().find(|n| id("szene", n) == id_) {
                    self.tun("obs_szene_setzen", json!({ "szene": n }), &format!("Szene „{}“ läuft.", kurz(&n)));
                }
            }
            _ if id_.starts_with("ton:") => {
                if let Some((n, stumm)) = s.ton().into_iter().find(|(n, _)| id("ton", n) == id_) {
                    let still = stumm != Some(true);
                    let satz = format!("„{}“ ist {}.", kurz(&n), if still { "stumm" } else { "wieder an" });
                    self.tun("obs_quelle_setzen", json!({ "quelle": n, "stumm": still }), &satz);
                }
            }
            _ => {
                let da = self.quellen.as_ref().and_then(|(szene, l)| {
                    l.iter().find(|q| format!("quelle:{}", q.kennung) == id_).map(|q| (szene.clone(), q.clone()))
                });
                if let Some((szene, q)) = da {
                    let satz =
                        format!("„{}“ ist {}.", kurz(&q.name), if q.sichtbar { "verborgen" } else { "zu sehen" });
                    self.tun(
                        "obs_quelle_setzen",
                        json!({ "szene": szene, "kennung": q.kennung, "sichtbar": !q.sichtbar }),
                        &satz,
                    );
                }
            }
        }
    }

    /// Die große Lage oben: was jetzt öffentlich ist, zuerst.
    fn lage(&self, s: &Stand) -> Value {
        let (live, auf) = (s.live(), s.nimmt_auf());
        let mut k = Kachel { id: "lage".into(), ..Default::default() };
        k.titel = match live {
            Some(true) => format!("LIVE seit {}", uhr(s.stream_ms())),
            Some(false) => "NICHT LIVE".into(),
            None => "Ob ein Stream läuft, ist unbekannt".into(),
        };
        k.untertitel = s.szene().map(|n| format!("Szene: {}", kurz(&n)));
        if live == Some(true) {
            k.marken.push(marke("Öffentlich", Ton::Fehler));
            k.knoepfe
                .push(knopf("stream:stopp", "Stream beenden").gefahr("Den Stream jetzt für alle Zuschauer beenden?"));
        }
        if live == Some(false) {
            k.knoepfe.push(knopf("stream:start", "Live gehen"));
        }
        if s.stream_neu() {
            k.marken.push(marke("OBS verbindet neu", Ton::Warnung));
        }
        match auf {
            Some(true) if s.pause() => k.marken.push(marke("AUFNAHME in Pause", Ton::Warnung)),
            Some(true) => k.marken.push(marke(format!("AUFNAHME {}", uhr(s.aufnahme_ms())), Ton::Info)),
            Some(false) => k.marken.push(marke("Keine Aufnahme", Ton::Gedaempft)),
            None => k.marken.push(marke("Aufnahme unbekannt", Ton::Warnung)),
        }
        if let Some(p) = s.verloren_prozent().filter(|p| live == Some(true) && *p >= 0.1) {
            k.marken.push(marke(format!("{} % Bilder verloren", format!("{p:.1}").replace('.', ",")), Ton::Warnung));
        }
        k.wert()
    }

    fn szenen(&self, s: &Stand, inhalt: &mut Vec<Value>) {
        let laeuft = s.szene();
        let alle = s.szenen();
        if alle.is_empty() {
            inhalt.push(text("OBS hat zu viele Szenen für diese Anzeige. Wechsle sie in OBS.", Ton::Warnung));
            return;
        }
        let k: Vec<Knopf> = alle
            .iter()
            .take(self.g.szenen_ansicht)
            .map(|n| {
                let b = knopf(id("szene", n), kurz(n));
                if laeuft.as_ref() == Some(n) {
                    b.haupt().aus(true).hilfe("Diese Szene läuft gerade.")
                } else {
                    b
                }
            })
            .collect();
        inhalt.push(gruppe("szenen", "Szenen", false, None, &k, vec![]));
        if alle.len() > k.len() {
            inhalt.push(text(format!("{} weitere Szenen gibt es nur in OBS.", alle.len() - k.len()), Ton::Gedaempft));
        }
    }

    fn ton(&self, s: &Stand) -> Value {
        let kinder: Vec<Value> = s
            .ton()
            .iter()
            .map(|(n, stumm)| {
                let (m, b) = match stumm {
                    Some(true) => (marke("stumm", Ton::Warnung), "Einschalten"),
                    Some(false) => (marke("an", Ton::Ok), "Stumm schalten"),
                    None => (marke("unbekannt", Ton::Gedaempft), "Stumm schalten"),
                };
                Kachel {
                    id: id("eingang", n),
                    titel: kurz(n),
                    marken: vec![m],
                    knoepfe: vec![knopf(id("ton", n), b)],
                    ..Default::default()
                }
                .wert()
            })
            .collect();
        let leer = kinder.is_empty().then(|| "OBS meldet kein Mikrofon und keinen Ton.".to_string());
        gruppe("ton", "Mikrofon und Ton", false, leer, &[], kinder)
    }

    fn aufnahme(&self, s: &Stand) -> Value {
        let an = s.nimmt_auf() == Some(true);
        let mut k = vec![if an {
            knopf("aufnahme:stopp", "Aufnahme beenden").haupt()
        } else {
            knopf("aufnahme:start", "Aufnahme starten").haupt()
        }];
        k.push(
            knopf("wiederholung", "Letzte Sekunden sichern")
                .hilfe("Geht, wenn in OBS der Wiederholungspuffer eingeschaltet ist und läuft."),
        );
        let mut kinder = Vec::new();
        if let Some(a) = s.aufnahmen().first().filter(|_| !an) {
            let satz = match a.clipper.as_str() {
                "fertig" => "Im Clipper",
                "laeuft" => "Wird in den Clipper gelegt",
                _ => {
                    k.push(knopf("clipper", "An den Clipper geben").hilfe(
                        "Legt aus der letzten Aufnahme ein Clipper-Projekt an. Die Datei bleibt auf diesem Rechner.",
                    ));
                    "Letzte Aufnahme"
                }
            };
            kinder.push(text(format!("{satz}: {}", kurz(&a.name)), Ton::Gedaempft));
        }
        if an {
            let mut f = feld("text", "Was passiert gerade? (freiwillig)", Feldtyp::Text, json!(self.marke_text));
            f.hilfe = Some("Merkt die jetzige Stelle der Aufnahme.".into());
            kinder.push(formular("marke", &[f], &[knopf("setzen", "Marke setzen")]));
        }
        let m: Vec<_> = self.buch.letzte_aufnahme().collect();
        if !m.is_empty() {
            kinder.push(text(if an { "Marken" } else { "Marken der letzten Aufnahme" }, Ton::Gedaempft));
        }
        for m in m.iter().rev().take(self.g.marken_ansicht) {
            let t = if m.text.is_empty() { format!("Marke {}", m.id) } else { m.text.clone() };
            kinder.push(text(format!("{}  {t}", uhr(m.ms)), Ton::Normal));
        }
        gruppe("aufnahme", "Aufnahme", false, None, &k, kinder)
    }

    fn quellen(&self) -> Value {
        let mut kinder = Vec::new();
        if let Some((_, l)) = &self.quellen {
            for q in l {
                let (m, b) = match q.sichtbar {
                    true => (marke("zu sehen", Ton::Ok), "Verbergen"),
                    false => (marke("verborgen", Ton::Gedaempft), "Zeigen"),
                };
                kinder.push(
                    Kachel {
                        id: format!("eintrag:{}", q.kennung),
                        titel: kurz(&q.name),
                        marken: vec![m],
                        knoepfe: vec![knopf(format!("quelle:{}", q.kennung), b)],
                        ..Default::default()
                    }
                    .wert(),
                );
            }
        }
        let info = (self.quellen_offen && kinder.is_empty()).then(|| "Diese Szene hat keine Quellen.".to_string());
        gruppe("quellen", "Quellen in dieser Szene", !self.quellen_offen, info, &[], kinder)
    }

    fn getrennt(&self, n: &Nein, inhalt: &mut Vec<Value>) {
        // Ein Abriss beendet weder Stream noch Aufnahme. Das muss dastehen, bevor jemand sich sicher fühlt.
        let offen = match self.lief {
            (true, _) => Some("Vorhin lief ein Stream. Er läuft in OBS wahrscheinlich weiter. Sieh in OBS nach."),
            (_, true) => Some("Vorhin lief eine Aufnahme. Sie läuft in OBS wahrscheinlich weiter. Sieh in OBS nach."),
            _ => None,
        };
        inhalt.push(
            Kachel {
                id: "lage".into(),
                titel: "OBS ist nicht verbunden".into(),
                untertitel: Some(n.message.clone()),
                ..Default::default()
            }
            .wert(),
        );
        // Die Antwort auf den letzten Klick. Ein „läuft“ von vorhin gilt nach dem Abriss nicht mehr und bleibt weg.
        match &self.meldung {
            Some((ton @ (Ton::Warnung | Ton::Fehler), t)) if *t != n.satz() => inhalt.push(text(t.clone(), *ton)),
            Some((Ton::Warnung | Ton::Fehler, _)) if self.stand.is_some() => {
                inhalt.push(text("Ob dein letzter Klick noch ankam, ist unsicher.", Ton::Warnung));
            }
            _ => {}
        }
        if let Some(t) = offen {
            inhalt.push(text(t, Ton::Warnung));
        }
        if !n.next.is_empty() {
            inhalt.push(text(format!("So geht es weiter: {}", n.next), Ton::Normal));
        }
    }
}

impl Default for Obs {
    fn default() -> Self {
        Self::neu()
    }
}

impl Modul for Obs {
    fn ereignis(&mut self, e: Ereignis) {
        if let Some(s) = Strom::aus(&e) {
            if s.quelle == leitung::STROM && s.v == 1 {
                let vorher = self.stand.as_ref().and_then(Stand::szene);
                self.setzen(Stand::aus(&s.daten));
                if vorher != self.stand.as_ref().and_then(Stand::szene) {
                    self.quellen_laden();
                }
            }
            self.buch = Buch::laden();
            return;
        }
        match e {
            // Ohne freigegebene Datenquelle meldet der Host nichts von selbst; der Takt reicht dann.
            Ereignis::Start => self.auffrischen(),
            Ereignis::Takt => {
                self.meldung_takte = self.meldung_takte.saturating_sub(1);
                if self.meldung_takte == 0 {
                    self.meldung = None;
                }
                self.auffrischen();
            }
            Ereignis::Eingabe { id, wert } if id.starts_with("obs_") => {
                let a = werkzeuge::rufen(&self.g, &id, &angebot::argumente(&wert));
                angebot::antworten(id, a);
            }
            Ereignis::Knopf { id } if id == "quellen" => {
                self.quellen_offen = !self.quellen_offen;
                self.quellen_laden();
            }
            Ereignis::Knopf { id } => self.knopf(&id),
            Ereignis::Formular { id, werte, .. } if id == "marke" => {
                let t = werte.get("text").and_then(Value::as_str).unwrap_or_default().to_string();
                let gesetzt = self.versuchen("obs_aufnahme", json!({ "tat": "marke", "text": t }), "Marke gesetzt.");
                // Endete die Aufnahme inzwischen, gibt es für den Text keine Stelle mehr.
                let vorbei = self.stand.as_ref().and_then(Stand::nimmt_auf) == Some(false);
                self.marke_text = if gesetzt || vorbei { String::new() } else { t };
            }
            _ => {}
        }
        self.buch = Buch::laden();
    }

    fn ansicht(&self) -> Ansicht {
        let mut a = Ansicht::neu("OBS Studio");
        let i = &mut a.inhalt;
        match (&self.stand, &self.abgewiesen) {
            (Some(s), _) => match s.getrennt() {
                Some(n) => self.getrennt(&n, i),
                None => {
                    i.push(self.lage(s));
                    if let Some((ton, t)) = &self.meldung {
                        i.push(text(t.clone(), *ton));
                    }
                    self.szenen(s, i);
                    i.push(self.ton(s));
                    i.push(self.aufnahme(s));
                    i.push(self.quellen());
                }
            },
            (None, Some(n)) => self.getrennt(n, i),
            (None, None) => i.push(text("Der Stand von OBS wird geladen.", Ton::Gedaempft)),
        }
        a
    }
}

jhmod_ki!("../ki.md");
jhmod_modul!(Obs, Obs::neu(), abi = 5);
