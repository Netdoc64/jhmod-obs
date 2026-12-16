//! Eine Quelle weich an einen Platz bringen.
//!
//! Das Modul rechnet alle Bilder vorher aus und schickt sie als ein Bündel; OBS spielt es im Takt seiner eigenen Bilder.
//! Einzelne Befehle je Bild würden ruckeln.
//!
//! Plätze sind Anteile der Leinwand und meinen die **Mitte** der Quelle. So trifft derselbe Wert bei jeder Auflösung, und
//! beim Vergrößern wandert nichts.

use jhmod_modul::{json, Value};

use crate::leitung::{schritt, Grenzen};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Art {
    Sanft,
    Gerade,
    Huepfen,
}

impl Art {
    pub fn aus(name: &str) -> Option<Art> {
        match name {
            "sanft" => Some(Art::Sanft),
            "gerade" => Some(Art::Gerade),
            "huepfen" => Some(Art::Huepfen),
            _ => None,
        }
    }

    /// Fortschritt 0 bis 1 zur Zeit `t` von 0 bis 1.
    fn weg(self, t: f64) -> f64 {
        match self {
            Art::Gerade => t,
            _ => t * t * (3.0 - 2.0 * t),
        }
    }

    /// Höhe über dem Weg: zwei Sprünge, der zweite kleiner.
    fn sprung(self, t: f64) -> f64 {
        match self {
            Art::Huepfen => (1.0 - t) * (2.0 * std::f64::consts::PI * t).sin().abs(),
            _ => 0.0,
        }
    }
}

/// Leinwand und Bilder je Sekunde, aus `GetVideoSettings`.
#[derive(Debug, Clone, Copy)]
pub struct Leinwand {
    pub breite: f64,
    pub hoehe: f64,
    pub bilder: f64,
}

impl Leinwand {
    pub fn aus(v: &Value) -> Option<Leinwand> {
        let z = |k: &str| v[k].as_f64().filter(|n| *n > 0.0);
        Some(Leinwand {
            breite: z("baseWidth")?,
            hoehe: z("baseHeight")?,
            bilder: z("fpsNumerator")? / z("fpsDenominator")?,
        })
    }
}

/// Platz einer Quelle: Mitte und Größe in Bildpunkten, Drehung in Grad.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Platz {
    pub x: f64,
    pub y: f64,
    /// Größe im Verhältnis zur jetzigen.
    pub faktor: f64,
    pub drehung: f64,
}

/// Was OBS über den Platz einer Quelle weiß. Die Position meint dort einen Ankerpunkt, nicht die Mitte.
#[derive(Debug, Clone)]
pub struct Lage {
    x: f64,
    y: f64,
    drehung: f64,
    pub breite: f64,
    hoehe: f64,
    /// Ankerpunkt: -0,5 links/oben, 0 Mitte, 0,5 rechts/unten.
    anker: (f64, f64),
    /// Feldnamen und Werte, die beim Vergrößern mitwachsen.
    groesse: [(&'static str, f64); 2],
}

impl Lage {
    pub fn aus(v: &Value) -> Option<Lage> {
        let z = |k: &str| v[k].as_f64();
        let o = |k: &str| z(k).unwrap_or(0.0);
        let rahmen = v["boundsType"].as_str().is_some_and(|b| b != "OBS_BOUNDS_NONE");
        let (groesse, breite, hoehe) = if rahmen {
            let (b, h) = (z("boundsWidth")?, z("boundsHeight")?);
            ([("boundsWidth", b), ("boundsHeight", h)], b, h)
        } else {
            let (sx, sy) = (z("scaleX")?, z("scaleY")?);
            let b = (z("sourceWidth")? - o("cropLeft") - o("cropRight")) * sx;
            let h = (z("sourceHeight")? - o("cropTop") - o("cropBottom")) * sy;
            ([("scaleX", sx), ("scaleY", sy)], b, h)
        };
        // Bits der Ausrichtung in OBS: 1 links, 2 rechts, 4 oben, 8 unten; keines heißt Mitte.
        let a = v["alignment"].as_u64().unwrap_or(5);
        let achse = |klein: u64, gross: u64| match (a & klein != 0, a & gross != 0) {
            (true, false) => -0.5,
            (false, true) => 0.5,
            _ => 0.0,
        };
        Some(Lage {
            x: z("positionX")?,
            y: z("positionY")?,
            drehung: o("rotation"),
            breite,
            hoehe,
            anker: (achse(1, 2), achse(4, 8)),
            groesse,
        })
    }

    /// Vom Ankerpunkt zur Mitte, bei Größe und Drehung.
    fn zur_mitte(&self, faktor: f64, drehung: f64) -> (f64, f64) {
        let (dx, dy) = (-self.anker.0 * self.breite * faktor, -self.anker.1 * self.hoehe * faktor);
        let (s, c) = drehung.to_radians().sin_cos();
        (dx * c - dy * s, dx * s + dy * c)
    }

    pub fn platz(&self) -> Platz {
        let (dx, dy) = self.zur_mitte(1.0, self.drehung);
        Platz { x: self.x + dx, y: self.y + dy, faktor: 1.0, drehung: self.drehung }
    }

    /// Mitte, Größe und Drehung als Anteile der Leinwand, wie Werkzeuge sie nennen.
    pub fn anteile(&self, l: &Leinwand) -> Value {
        let r = |v: f64| (v * 1e4).round() / 1e4;
        let p = self.platz();
        json!({ "x": r(p.x / l.breite), "y": r(p.y / l.hoehe), "breite": r(self.breite.abs() / l.breite),
            "hoehe": r(self.hoehe.abs() / l.hoehe), "drehung": p.drehung })
    }

    /// Die Felder für `SetSceneItemTransform`, damit die Quelle bei `p` steht. Nur was sich ändert.
    fn felder(&self, p: &Platz, ziel: &Platz) -> Value {
        let (dx, dy) = self.zur_mitte(p.faktor, p.drehung);
        let mut v = json!({ "positionX": rund(p.x - dx), "positionY": rund(p.y - dy) });
        if ziel.faktor != 1.0 {
            for (name, wert) in self.groesse {
                v[name] = json!((wert * p.faktor * 1e5).round() / 1e5);
            }
        }
        if ziel.drehung != self.drehung {
            v["rotation"] = json!(rund(p.drehung));
        }
        v
    }
}

fn rund(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

/// Das fertige Bündel und wie lange es wirklich dauert.
#[derive(Debug)]
pub struct Plan {
    pub schritte: Vec<Value>,
    pub dauer_ms: u64,
}

/// Welche Quelle sich bewegt und wo sie jetzt steht.
pub struct Wen<'a> {
    pub szene: &'a str,
    pub kennung: i64,
    pub lage: &'a Lage,
}

/// Ein Punkt einer Bahn: Abstand vom Platz der Quelle, `x` und `y` als Anteil der Leinwand.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Punkt {
    pub bei: f64,
    pub x: f64,
    pub y: f64,
    pub drehung: f64,
    /// Zuwachs der Größe: 0,1 ist ein Zehntel größer.
    pub mass: f64,
}

impl Punkt {
    fn gleich(&self, p: &Punkt) -> bool {
        (self.x, self.y, self.drehung, self.mass) == (p.x, p.y, p.drehung, p.mass)
    }
}

/// Liest eine Bahn: zeitlich geordnet, Anfang und Ende am Platz der Quelle. So bleibt nie etwas verschoben stehen.
pub fn bahn_lesen(g: &Grenzen, v: &Value) -> Option<Vec<Punkt>> {
    let l = v.as_array().filter(|l| (2..=g.bahn_punkte_max).contains(&l.len()))?;
    let z = |p: &Value, k: &str, von: f64, bis: f64| match &p[k] {
        Value::Null => Some(0.0),
        w => w.as_f64().filter(|n| (von..=bis).contains(n)),
    };
    let bahn: Vec<Punkt> = l
        .iter()
        .map(|p| {
            Some(Punkt {
                bei: p["bei"].as_f64()?,
                x: z(p, "x", -1.0, 1.0)?,
                y: z(p, "y", -1.0, 1.0)?,
                drehung: z(p, "drehung", -360.0, 360.0)?,
                mass: z(p, "mass", -0.9, 3.0)?,
            })
        })
        .collect::<Option<_>>()?;
    let daheim = |bei: f64| Punkt { bei, x: 0.0, y: 0.0, drehung: 0.0, mass: 0.0 };
    let rund = bahn.first() == Some(&daheim(0.0)) && bahn.last() == Some(&daheim(1.0));
    (rund && bahn.windows(2).all(|p| p[0].bei < p[1].bei) && bahn.windows(2).any(|p| !p[0].gleich(&p[1])))
        .then_some(bahn)
}

/// Rechnet eine Bahn. Wo sie stillsteht, wartet OBS in einem Schritt; die Haltepunkte gehen in die Stücke, die sich bewegen.
pub fn planen_bahn(g: &Grenzen, l: &Leinwand, wen: &Wen, bahn: &[Punkt], ms: u64) -> Plan {
    let Wen { szene, kennung, lage } = *wen;
    let start = lage.platz();
    // Jedes Stück braucht wenigstens ein Bild.
    let bilder =
        ((ms as f64 * l.bilder / 1000.0).round() as u64).clamp(bahn.len() as u64, g.bilder_max.max(bahn.len() as u64));
    let mut punkte = (g.schritte_max as u64).saturating_sub(1) / 2;
    // Was sich irgendwo auf der Bahn ändert, steht in jedem Schritt, auch im letzten.
    let marke = Platz {
        faktor: if bahn.iter().any(|p| p.mass != 0.0) { 2.0 } else { 1.0 },
        drehung: if bahn.iter().any(|p| p.drehung != 0.0) { f64::INFINITY } else { lage.drehung },
        ..start
    };
    let bewegt: f64 = bahn.windows(2).filter(|p| !p[0].gleich(&p[1])).map(|p| p[1].bei - p[0].bei).sum();
    loop {
        let frei = punkte.saturating_sub(bahn.len() as u64 - 1);
        let mut schritte = Vec::new();
        let mut vorher = 0;
        for p in bahn.windows(2) {
            let (a, b) = (&p[0], &p[1]);
            let (von, bis) = ((a.bei * bilder as f64).round() as u64, (b.bei * bilder as f64).round() as u64);
            let n = if a.gleich(b) { 1 } else { 1 + ((b.bei - a.bei) / bewegt * frei as f64) as u64 };
            for i in 1..=n {
                let bild = von + (bis.saturating_sub(von)) * i / n;
                if bild <= vorher {
                    continue;
                }
                schritte.push(schritt("Sleep", json!({ "sleepFrames": bild - vorher })));
                vorher = bild;
                let w = Art::Sanft.weg(i as f64 / n as f64);
                let m = |x: f64, y: f64| x + (y - x) * w;
                let hier = if bild == bilder {
                    start
                } else {
                    Platz {
                        x: start.x + m(a.x, b.x) * l.breite,
                        y: start.y + m(a.y, b.y) * l.hoehe,
                        faktor: 1.0 + m(a.mass, b.mass),
                        drehung: start.drehung + m(a.drehung, b.drehung),
                    }
                };
                schritte.push(schritt(
                    "SetSceneItemTransform",
                    json!({ "sceneName": szene, "sceneItemId": kennung, "sceneItemTransform": lage.felder(&hier, &marke) }),
                ));
            }
        }
        schritte.push(schritt("GetSceneItemTransform", json!({ "sceneName": szene, "sceneItemId": kennung })));
        if frei == 0 || json!({ "schritte": schritte, "bildgenau": true }).to_string().len() <= g.args_max_bytes {
            return Plan { schritte, dauer_ms: (bilder as f64 * 1000.0 / l.bilder).round() as u64 };
        }
        punkte /= 2;
    }
}

/// Rechnet die Bewegung nach `ziel`. Der letzte Schritt liest den Platz zurück.
pub fn planen(g: &Grenzen, l: &Leinwand, wen: &Wen, ziel: &Platz, art: Art, ms: u64) -> Plan {
    let Wen { szene, kennung, lage } = *wen;
    let start = lage.platz();
    let bilder = ((ms as f64 * l.bilder / 1000.0).round() as u64).clamp(1, g.bilder_max.max(1));
    let hoehe = g.huepf_hoehe * l.hoehe;
    // Je Haltepunkt ein Schritt Warten und ein Schritt Setzen; einer bleibt für das Zurücklesen.
    let mut punkte = bilder.min((g.schritte_max as u64).saturating_sub(1) / 2).max(1);
    loop {
        let mut schritte = Vec::new();
        let mut vorher = 0;
        for i in 1..=punkte {
            let bild = bilder * i / punkte;
            schritte.push(schritt("Sleep", json!({ "sleepFrames": bild - vorher })));
            vorher = bild;
            let t = i as f64 / punkte as f64;
            let w = art.weg(t);
            let zwischen = |a: f64, b: f64| a + (b - a) * w;
            let p = if i == punkte {
                *ziel
            } else {
                Platz {
                    x: zwischen(start.x, ziel.x),
                    y: zwischen(start.y, ziel.y) - hoehe * art.sprung(t),
                    faktor: zwischen(1.0, ziel.faktor),
                    drehung: zwischen(start.drehung, ziel.drehung),
                }
            };
            schritte.push(schritt(
                "SetSceneItemTransform",
                json!({ "sceneName": szene, "sceneItemId": kennung, "sceneItemTransform": lage.felder(&p, ziel) }),
            ));
        }
        schritte.push(schritt("GetSceneItemTransform", json!({ "sceneName": szene, "sceneItemId": kennung })));
        // Ein sehr langer Szenenname kann das Bündel zu groß machen: dann weniger Haltepunkte.
        if punkte == 1 || json!({ "schritte": schritte, "bildgenau": true }).to_string().len() <= g.args_max_bytes {
            return Plan { schritte, dauer_ms: (bilder as f64 * 1000.0 / l.bilder).round() as u64 };
        }
        punkte /= 2;
    }
}
