//! SQLite storage: dictation history, speaker profiles, unknown voices, dictionary.

use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Latency {
    pub stt: Option<u32>,
    pub speaker: Option<u32>,
    pub clean: Option<u32>,
    pub check: Option<u32>,
    pub insert: Option<u32>,
    pub total: u32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Dictation {
    pub id: i64,
    pub ts: i64,
    pub app: String,
    pub app_key: String,
    pub host: Option<String>,
    pub exe: String,
    pub title: String,
    pub kind: String,
    pub method: String,
    pub speaker_id: Option<i64>,
    pub speaker: String,
    pub speaker_conf: u8,
    pub raw: String,
    pub cleaned: String,
    pub final_text: String,
    pub words: u32,
    pub duration_ms: u32,
    pub latency: Latency,
    pub fillers: Vec<String>,
    pub change_rate: f64,
    pub edited_text: Option<String>,
    pub edited_words: Option<u32>,
    pub audio: bool,
    pub style: String,
    pub commands: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Speaker {
    pub id: i64,
    pub name: String,
    pub color: String,
    pub is_me: bool,
    #[serde(skip_serializing)]
    pub centroid: Vec<f32>,
    pub samples: u32,
    pub learned_secs: f64,
    /// "auto" follows per-app styles.
    pub style: String,
    pub corrections: Vec<(String, String)>,
    pub created: i64,
    pub last_used: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Unknown {
    pub id: i64,
    #[serde(skip_serializing)]
    pub centroid: Vec<f32>,
    pub count: u32,
    pub first_ts: i64,
    pub last_ts: i64,
    pub last_dictation: Option<i64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DictEntry {
    pub id: i64,
    /// "word" | "replace" | "command" | "snippet"
    pub kind: String,
    pub key: String,
    pub value: String,
    pub speaker_id: Option<i64>,
    pub enabled: bool,
    pub uses: u32,
}

pub struct Db {
    c: Connection,
}

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS dictations(
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  ts INTEGER NOT NULL, app TEXT NOT NULL, app_key TEXT NOT NULL, host TEXT, exe TEXT, title TEXT,
  kind TEXT, method TEXT, speaker_id INTEGER, speaker TEXT, speaker_conf INTEGER,
  raw TEXT, cleaned TEXT, final_text TEXT, words INTEGER, duration_ms INTEGER, latency TEXT,
  fillers TEXT, change_rate REAL, edited_text TEXT, edited_words INTEGER, audio INTEGER DEFAULT 0,
  style TEXT, commands TEXT);
CREATE INDEX IF NOT EXISTS dictations_ts ON dictations(ts);
CREATE TABLE IF NOT EXISTS speakers(
  id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL, color TEXT, is_me INTEGER DEFAULT 0,
  centroid TEXT, samples INTEGER DEFAULT 0, learned_secs REAL DEFAULT 0, style TEXT DEFAULT 'auto',
  corrections TEXT DEFAULT '[]', created INTEGER, last_used INTEGER DEFAULT 0);
CREATE TABLE IF NOT EXISTS unknown_voices(
  id INTEGER PRIMARY KEY AUTOINCREMENT, centroid TEXT, count INTEGER, first_ts INTEGER, last_ts INTEGER, last_dictation INTEGER);
CREATE TABLE IF NOT EXISTS dictionary(
  id INTEGER PRIMARY KEY AUTOINCREMENT, kind TEXT NOT NULL, key TEXT NOT NULL, value TEXT DEFAULT '',
  speaker_id INTEGER, enabled INTEGER DEFAULT 1, uses INTEGER DEFAULT 0);
"#;

fn js<T: Serialize>(v: &T) -> String {
    serde_json::to_string(v).unwrap_or_default()
}
fn pj<T: for<'de> Deserialize<'de> + Default>(s: Option<String>) -> T {
    s.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

fn dictation_from(r: &Row) -> rusqlite::Result<Dictation> {
    Ok(Dictation {
        id: r.get("id")?,
        ts: r.get("ts")?,
        app: r.get("app")?,
        app_key: r.get("app_key")?,
        host: r.get("host")?,
        exe: r.get::<_, Option<String>>("exe")?.unwrap_or_default(),
        title: r.get::<_, Option<String>>("title")?.unwrap_or_default(),
        kind: r.get::<_, Option<String>>("kind")?.unwrap_or_default(),
        method: r.get::<_, Option<String>>("method")?.unwrap_or_default(),
        speaker_id: r.get("speaker_id")?,
        speaker: r.get::<_, Option<String>>("speaker")?.unwrap_or_default(),
        speaker_conf: r.get::<_, Option<i64>>("speaker_conf")?.unwrap_or(0) as u8,
        raw: r.get::<_, Option<String>>("raw")?.unwrap_or_default(),
        cleaned: r.get::<_, Option<String>>("cleaned")?.unwrap_or_default(),
        final_text: r.get::<_, Option<String>>("final_text")?.unwrap_or_default(),
        words: r.get::<_, Option<i64>>("words")?.unwrap_or(0) as u32,
        duration_ms: r.get::<_, Option<i64>>("duration_ms")?.unwrap_or(0) as u32,
        latency: pj(r.get("latency")?),
        fillers: pj(r.get("fillers")?),
        change_rate: r.get::<_, Option<f64>>("change_rate")?.unwrap_or(0.0),
        edited_text: r.get("edited_text")?,
        edited_words: r.get::<_, Option<i64>>("edited_words")?.map(|x| x as u32),
        audio: r.get::<_, Option<i64>>("audio")?.unwrap_or(0) != 0,
        style: r.get::<_, Option<String>>("style")?.unwrap_or_default(),
        commands: pj(r.get("commands")?),
    })
}

fn speaker_from(r: &Row) -> rusqlite::Result<Speaker> {
    Ok(Speaker {
        id: r.get("id")?,
        name: r.get("name")?,
        color: r.get::<_, Option<String>>("color")?.unwrap_or_default(),
        is_me: r.get::<_, i64>("is_me")? != 0,
        centroid: pj(r.get("centroid")?),
        samples: r.get::<_, i64>("samples")? as u32,
        learned_secs: r.get("learned_secs")?,
        style: r.get::<_, Option<String>>("style")?.unwrap_or_else(|| "auto".into()),
        corrections: pj(r.get("corrections")?),
        created: r.get::<_, Option<i64>>("created")?.unwrap_or(0),
        last_used: r.get::<_, Option<i64>>("last_used")?.unwrap_or(0),
    })
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct HistoryQuery {
    pub q: Option<String>,
    pub app: Option<String>,
    /// "search" limits to search boxes / address bars.
    pub kind: Option<String>,
    /// Only rows at or after this unix-ms timestamp.
    pub since: Option<i64>,
    pub speaker_id: Option<i64>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

impl Db {
    pub fn open(path: &Path) -> Result<Db, String> {
        let c = Connection::open(path).map_err(|e| e.to_string())?;
        c.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;").map_err(|e| e.to_string())?;
        c.execute_batch(SCHEMA).map_err(|e| e.to_string())?;
        Ok(Db { c })
    }

    // ---------------- dictations

    pub fn insert_dictation(&self, d: &Dictation) -> Result<i64, String> {
        self.c
            .execute(
                "INSERT INTO dictations(ts,app,app_key,host,exe,title,kind,method,speaker_id,speaker,speaker_conf,raw,cleaned,final_text,words,duration_ms,latency,fillers,change_rate,audio,style,commands)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22)",
                params![
                    d.ts, d.app, d.app_key, d.host, d.exe, d.title, d.kind, d.method, d.speaker_id, d.speaker, d.speaker_conf as i64, d.raw, d.cleaned,
                    d.final_text, d.words as i64, d.duration_ms as i64, js(&d.latency), js(&d.fillers), d.change_rate, d.audio as i64, d.style, js(&d.commands)
                ],
            )
            .map_err(|e| e.to_string())?;
        Ok(self.c.last_insert_rowid())
    }

    pub fn get_dictation(&self, id: i64) -> Option<Dictation> {
        self.c.query_row("SELECT * FROM dictations WHERE id=?1", [id], dictation_from).optional().ok().flatten()
    }

    pub fn history(&self, q: &HistoryQuery) -> Vec<Dictation> {
        let mut sql = String::from("SELECT * FROM dictations WHERE 1=1");
        let mut args: Vec<rusqlite::types::Value> = Vec::new();
        if let Some(s) = q.q.as_ref().filter(|s| !s.trim().is_empty()) {
            sql.push_str(" AND (final_text LIKE ? OR raw LIKE ? OR app LIKE ?)");
            let pat = format!("%{}%", s.trim());
            args.extend([pat.clone().into(), pat.clone().into(), pat.into()]);
        }
        if let Some(a) = q.app.as_ref().filter(|s| !s.is_empty()) {
            sql.push_str(" AND app = ?");
            args.push(a.clone().into());
        }
        if q.kind.as_deref() == Some("search") {
            sql.push_str(" AND kind IN ('search','address_bar')");
        }
        if let Some(t) = q.since {
            sql.push_str(" AND ts >= ?");
            args.push(t.into());
        }
        if let Some(s) = q.speaker_id {
            sql.push_str(" AND speaker_id = ?");
            args.push(s.into());
        }
        sql.push_str(" ORDER BY ts DESC LIMIT ? OFFSET ?");
        args.push(q.limit.unwrap_or(50).into());
        args.push(q.offset.unwrap_or(0).into());
        let Ok(mut st) = self.c.prepare(&sql) else { return vec![] };
        let rows = st.query_map(rusqlite::params_from_iter(args), dictation_from);
        rows.map(|r| r.filter_map(|x| x.ok()).collect()).unwrap_or_default()
    }

    pub fn all_dictations(&self) -> Vec<Dictation> {
        let Ok(mut st) = self.c.prepare("SELECT * FROM dictations ORDER BY ts ASC") else { return vec![] };
        let rows = st.query_map([], dictation_from);
        rows.map(|r| r.filter_map(|x| x.ok()).collect()).unwrap_or_default()
    }

    pub fn apps(&self) -> Vec<(String, i64)> {
        let Ok(mut st) = self.c.prepare("SELECT app, COUNT(*) n FROM dictations GROUP BY app ORDER BY n DESC LIMIT 12") else { return vec![] };
        let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)));
        rows.map(|r| r.filter_map(|x| x.ok()).collect()).unwrap_or_default()
    }

    pub fn update_cleaned(&self, id: i64, cleaned: &str, final_text: &str, style: &str, change_rate: f64) -> Result<(), String> {
        self.c
            .execute("UPDATE dictations SET cleaned=?2, final_text=?3, style=?4, change_rate=?5, words=?6 WHERE id=?1", params![id, cleaned, final_text, style, change_rate, halo_core::text::word_count(final_text) as i64])
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    pub fn set_edit(&self, id: i64, text: &str, edited_words: u32) -> Result<(), String> {
        self.c.execute("UPDATE dictations SET edited_text=?2, edited_words=?3 WHERE id=?1", params![id, text, edited_words as i64]).map(|_| ()).map_err(|e| e.to_string())
    }

    pub fn set_audio(&self, id: i64, has: bool) {
        let _ = self.c.execute("UPDATE dictations SET audio=?2 WHERE id=?1", params![id, has as i64]);
    }

    pub fn set_speaker_for(&self, id: i64, speaker_id: i64, name: &str) {
        let _ = self.c.execute("UPDATE dictations SET speaker_id=?2, speaker=?3 WHERE id=?1", params![id, speaker_id, name]);
    }

    pub fn delete_dictation(&self, id: i64) {
        let _ = self.c.execute("DELETE FROM dictations WHERE id=?1", [id]);
    }

    pub fn clear_history(&self) {
        let _ = self.c.execute("DELETE FROM dictations", []);
    }

    /// Delete history older than `before_ms`; returns ids removed (for their audio files).
    pub fn prune(&self, before_ms: i64) -> Vec<i64> {
        let ids: Vec<i64> = self
            .c
            .prepare("SELECT id FROM dictations WHERE ts < ?1")
            .and_then(|mut st| {
                let v = st.query_map([before_ms], |r| r.get(0)).map(|r| r.filter_map(|x| x.ok()).collect());
                v
            })
            .unwrap_or_default();
        let _ = self.c.execute("DELETE FROM dictations WHERE ts < ?1", [before_ms]);
        ids
    }

    pub fn audio_before(&self, before_ms: i64) -> Vec<i64> {
        let ids: Vec<i64> = self
            .c
            .prepare("SELECT id FROM dictations WHERE ts < ?1 AND audio=1")
            .and_then(|mut st| {
                let v = st.query_map([before_ms], |r| r.get(0)).map(|r| r.filter_map(|x| x.ok()).collect());
                v
            })
            .unwrap_or_default();
        let _ = self.c.execute("UPDATE dictations SET audio=0 WHERE ts < ?1", [before_ms]);
        ids
    }

    pub fn speaker_word_counts(&self) -> Vec<(i64, i64, i64)> {
        self.c
            .prepare("SELECT speaker_id, SUM(words), COUNT(*) FROM dictations WHERE speaker_id IS NOT NULL GROUP BY speaker_id")
            .and_then(|mut st| {
                let v = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map(|r| r.filter_map(|x| x.ok()).collect());
                v
            })
            .unwrap_or_default()
    }

    // ---------------- speakers

    pub fn speakers(&self) -> Vec<Speaker> {
        let Ok(mut st) = self.c.prepare("SELECT * FROM speakers ORDER BY is_me DESC, id ASC") else { return vec![] };
        let rows = st.query_map([], speaker_from);
        rows.map(|r| r.filter_map(|x| x.ok()).collect()).unwrap_or_default()
    }

    pub fn speaker(&self, id: i64) -> Option<Speaker> {
        self.c.query_row("SELECT * FROM speakers WHERE id=?1", [id], speaker_from).optional().ok().flatten()
    }

    pub fn add_speaker(&self, name: &str, color: &str, is_me: bool, centroid: &[f32], samples: u32, secs: f64, now: i64) -> Result<i64, String> {
        if is_me {
            let _ = self.c.execute("UPDATE speakers SET is_me=0", []);
        }
        self.c
            .execute(
                "INSERT INTO speakers(name,color,is_me,centroid,samples,learned_secs,style,corrections,created,last_used) VALUES(?1,?2,?3,?4,?5,?6,'auto','[]',?7,?7)",
                params![name, color, is_me as i64, js(&centroid), samples as i64, secs, now],
            )
            .map_err(|e| e.to_string())?;
        Ok(self.c.last_insert_rowid())
    }

    pub fn update_speaker_voice(&self, id: i64, centroid: &[f32], samples: u32, secs: f64, now: i64) {
        let _ = self.c.execute(
            "UPDATE speakers SET centroid=?2, samples=?3, learned_secs=?4, last_used=?5 WHERE id=?1",
            params![id, js(&centroid), samples as i64, secs, now],
        );
    }

    pub fn touch_speaker(&self, id: i64, now: i64) {
        let _ = self.c.execute("UPDATE speakers SET last_used=?2 WHERE id=?1", params![id, now]);
    }

    pub fn rename_speaker(&self, id: i64, name: &str) {
        let _ = self.c.execute("UPDATE speakers SET name=?2 WHERE id=?1", params![id, name]);
        let _ = self.c.execute("UPDATE dictations SET speaker=?2 WHERE speaker_id=?1", params![id, name]);
    }

    pub fn set_speaker_style(&self, id: i64, style: &str) {
        let _ = self.c.execute("UPDATE speakers SET style=?2 WHERE id=?1", params![id, style]);
    }

    pub fn set_me(&self, id: i64) {
        let _ = self.c.execute("UPDATE speakers SET is_me = (id = ?1)", [id]);
    }

    pub fn set_corrections(&self, id: i64, c: &[(String, String)]) {
        let _ = self.c.execute("UPDATE speakers SET corrections=?2 WHERE id=?1", params![id, js(&c)]);
    }

    pub fn delete_speaker(&self, id: i64) {
        let _ = self.c.execute("DELETE FROM speakers WHERE id=?1", [id]);
        let _ = self.c.execute("DELETE FROM dictionary WHERE speaker_id=?1", [id]);
        let _ = self.c.execute("UPDATE dictations SET speaker_id=NULL WHERE speaker_id=?1", [id]);
    }

    pub fn merge_speakers(&self, from: i64, into: i64) {
        let _ = self.c.execute("UPDATE dictations SET speaker_id=?2, speaker=(SELECT name FROM speakers WHERE id=?2) WHERE speaker_id=?1", params![from, into]);
        let _ = self.c.execute("UPDATE dictionary SET speaker_id=?2 WHERE speaker_id=?1", params![from, into]);
        let _ = self.c.execute("DELETE FROM speakers WHERE id=?1", [from]);
    }

    // ---------------- unknown voices

    pub fn unknowns(&self) -> Vec<Unknown> {
        let Ok(mut st) = self.c.prepare("SELECT * FROM unknown_voices ORDER BY last_ts DESC") else { return vec![] };
        let rows = st.query_map([], |r| {
            Ok(Unknown {
                id: r.get("id")?,
                centroid: pj(r.get("centroid")?),
                count: r.get::<_, i64>("count")? as u32,
                first_ts: r.get("first_ts")?,
                last_ts: r.get("last_ts")?,
                last_dictation: r.get("last_dictation")?,
            })
        });
        rows.map(|r| r.filter_map(|x| x.ok()).collect()).unwrap_or_default()
    }

    pub fn upsert_unknown(&self, id: Option<i64>, centroid: &[f32], count: u32, now: i64, dictation: i64) {
        match id {
            Some(id) => {
                let _ = self.c.execute("UPDATE unknown_voices SET centroid=?2, count=?3, last_ts=?4, last_dictation=?5 WHERE id=?1", params![id, js(&centroid), count as i64, now, dictation]);
            }
            None => {
                let _ = self.c.execute(
                    "INSERT INTO unknown_voices(centroid,count,first_ts,last_ts,last_dictation) VALUES(?1,?2,?3,?3,?4)",
                    params![js(&centroid), count as i64, now, dictation],
                );
            }
        }
    }

    pub fn delete_unknown(&self, id: i64) {
        let _ = self.c.execute("DELETE FROM unknown_voices WHERE id=?1", [id]);
    }

    // ---------------- dictionary

    pub fn dictionary(&self) -> Vec<DictEntry> {
        let Ok(mut st) = self.c.prepare("SELECT * FROM dictionary ORDER BY kind, key COLLATE NOCASE") else { return vec![] };
        let rows = st.query_map([], |r| {
            Ok(DictEntry {
                id: r.get("id")?,
                kind: r.get("kind")?,
                key: r.get("key")?,
                value: r.get::<_, Option<String>>("value")?.unwrap_or_default(),
                speaker_id: r.get("speaker_id")?,
                enabled: r.get::<_, i64>("enabled")? != 0,
                uses: r.get::<_, i64>("uses")? as u32,
            })
        });
        rows.map(|r| r.filter_map(|x| x.ok()).collect()).unwrap_or_default()
    }

    pub fn dict_upsert(&self, e: &DictEntry) -> Result<i64, String> {
        if e.id > 0 {
            self.c
                .execute("UPDATE dictionary SET kind=?2,key=?3,value=?4,speaker_id=?5,enabled=?6 WHERE id=?1", params![e.id, e.kind, e.key, e.value, e.speaker_id, e.enabled as i64])
                .map_err(|x| x.to_string())?;
            Ok(e.id)
        } else {
            self.c
                .execute("INSERT INTO dictionary(kind,key,value,speaker_id,enabled) VALUES(?1,?2,?3,?4,?5)", params![e.kind, e.key, e.value, e.speaker_id, e.enabled as i64])
                .map_err(|x| x.to_string())?;
            Ok(self.c.last_insert_rowid())
        }
    }

    pub fn dict_delete(&self, id: i64) {
        let _ = self.c.execute("DELETE FROM dictionary WHERE id=?1", [id]);
    }

    pub fn dict_used(&self, ids: &[i64]) {
        for id in ids {
            let _ = self.c.execute("UPDATE dictionary SET uses=uses+1 WHERE id=?1", [id]);
        }
    }
}
