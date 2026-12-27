//! Recordings of sessions: what a terminal showed, and when. They can be searched and played back.
//!
//! Each is a file of its own next to the vault, and only the vault opens it. It has a random key, which the first
//! line keeps encrypted with the key that the vault has for its files. So a session can go on recording while the
//! vault is locked, without a key in memory that opens any other recording. After the first line come pieces, each
//! with its length in front. Their number is part of what is authenticated, so none can be left out or moved.

use std::{
    fs::File,
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant, UNIX_EPOCH},
};

use base64::{Engine, engine::general_purpose::STANDARD as B64};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use zeroize::{Zeroize, Zeroizing};

use crate::{
    error::{Error, Result},
    model::*,
    state::Core,
    vault::{
        Origin,
        crypto::{self, Key, Sealed},
    },
};

const ENDING: &str = "postern-recording";
/// Output waits for so long before it is written, so that every key does not become a piece of its own.
const WAIT: Duration = Duration::from_secs(2);
const PIECE: usize = 64 * 1024;
/// More than a piece with its padding ever is.
const LONGEST: usize = 4 * 1024 * 1024;
const HITS: usize = 500;

/// The first line of the file, readable for everyone. It says nothing about the session.
#[derive(Serialize, Deserialize)]
struct Head {
    version: u32,
    vault: String,
    key: Sealed,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct About {
    pub node_id: String,
    pub name: String,
    pub target: String,
    pub username: String,
    pub protocol: Protocol,
    pub started_at: i64,
    pub cols: u32,
    pub rows: u32,
}

/// Something that happened, so many milliseconds after the start.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Moment {
    Output(u32, Vec<u8>),
    Size(u32, u32, u32),
}

fn pack(moments: &[Moment]) -> Zeroizing<Vec<u8>> {
    let mut out = Zeroizing::new(Vec::new());
    for moment in moments {
        match moment {
            Moment::Output(at, bytes) => {
                out.push(1);
                out.extend(at.to_le_bytes());
                out.extend((bytes.len() as u32).to_le_bytes());
                out.extend(bytes);
            }
            Moment::Size(at, cols, rows) => {
                out.push(2);
                out.extend([*at, *cols, *rows].iter().flat_map(|n| n.to_le_bytes()));
            }
        }
    }
    out
}

fn unpack(mut data: &[u8]) -> Option<Vec<Moment>> {
    fn number(data: &mut &[u8]) -> Option<u32> {
        let (first, rest) = data.split_first_chunk::<4>()?;
        *data = rest;
        Some(u32::from_le_bytes(*first))
    }
    let mut out = Vec::new();
    while let Some((kind, rest)) = data.split_first() {
        data = rest;
        let at = number(&mut data)?;
        match kind {
            1 => {
                let length = number(&mut data)? as usize;
                out.push(Moment::Output(at, data.get(..length)?.to_vec()));
                data = &data[length..];
            }
            2 => out.push(Moment::Size(at, number(&mut data)?, number(&mut data)?)),
            _ => return None,
        }
    }
    Some(out)
}

fn aad(id: &str, piece: u64) -> String {
    format!("{ENDING}|1|{id}|{piece}")
}

/// Writes the output of a session, either for this vault only or as plain text.
pub(crate) struct Recorder {
    file: File,
    /// Nothing for a readable log.
    sealed: Option<(String, Key)>,
    pieces: u64,
    waiting: Vec<Moment>,
    size: usize,
    started: Instant,
    flushed: Instant,
}

impl Recorder {
    pub fn output(&mut self, bytes: &[u8]) {
        if self.sealed.is_none() {
            let _ = self.file.write_all(bytes);
            return;
        }
        let at = self.started.elapsed().as_millis() as u32;
        match self.waiting.last_mut() {
            Some(Moment::Output(then, known)) if at - *then < 15 => known.extend_from_slice(bytes),
            _ => self.waiting.push(Moment::Output(at, bytes.to_vec())),
        }
        self.size += bytes.len();
        if self.size >= PIECE || self.flushed.elapsed() >= WAIT {
            self.flush();
        }
    }

    pub fn resized(&mut self, cols: u32, rows: u32) {
        if self.sealed.is_some() {
            self.waiting.push(Moment::Size(self.started.elapsed().as_millis() as u32, cols, rows));
        }
    }

    pub fn flush(&mut self) {
        self.flushed = Instant::now();
        if self.waiting.is_empty() {
            return;
        }
        let plain = pack(&self.waiting);
        for moment in &mut self.waiting {
            if let Moment::Output(_, bytes) = moment {
                bytes.zeroize();
            }
        }
        self.waiting.clear();
        self.size = 0;
        if let Err(e) = self.piece(&plain) {
            tracing::warn!("a recording could not be written: {e}");
        }
    }

    fn piece(&mut self, plain: &[u8]) -> Result<()> {
        let Some((id, key)) = &self.sealed else { return Ok(()) };
        let data = crypto::seal_raw(key, plain, aad(id, self.pieces).as_bytes())?;
        self.pieces += 1;
        // In one go, so that a crash leaves at most one half of a piece at the end.
        self.file.write_all(&[&(data.len() as u32).to_le_bytes(), data.as_slice()].concat())?;
        Ok(())
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.flush();
    }
}

/// A recording that was opened for reading.
struct Reader {
    file: BufReader<File>,
    id: String,
    key: Key,
    piece: u64,
}

impl Reader {
    fn next(&mut self) -> Result<Option<Zeroizing<Vec<u8>>>> {
        let mut length = [0; 4];
        // A piece that is cut off is where the computer was switched off.
        if self.file.read_exact(&mut length).is_err() {
            return Ok(None);
        }
        let length = u32::from_le_bytes(length) as usize;
        let damaged = || Error::Invalid("This recording is damaged.".into());
        if length > LONGEST {
            return Err(damaged());
        }
        let mut data = vec![0; length];
        if self.file.read_exact(&mut data).is_err() {
            return Ok(None);
        }
        let plain = crypto::open_raw(&self.key, &data, aad(&self.id, self.piece).as_bytes()).ok_or_else(damaged)?;
        self.piece += 1;
        Ok(Some(plain))
    }

    fn moments(&mut self) -> Result<Option<Vec<Moment>>> {
        let Some(plain) = self.next()? else { return Ok(None) };
        unpack(&plain).map(Some).ok_or_else(|| Error::Invalid("This recording is damaged.".into()))
    }

    fn skip(&mut self) -> Result<bool> {
        let mut length = [0; 4];
        if self.file.read_exact(&mut length).is_err() {
            return Ok(false);
        }
        self.file.seek_relative(i64::from(u32::from_le_bytes(length)))?;
        self.piece += 1;
        Ok(true)
    }
}

/// Turns what a terminal gets into the lines that a person saw, roughly: without colours and other commands.
#[derive(Default)]
struct Plain {
    state: Escape,
    line: Vec<u8>,
    /// Where the next character goes, since progress bars and prompts write over what is there.
    at: usize,
}

#[derive(Default, Clone, Copy, PartialEq)]
enum Escape {
    #[default]
    None,
    Begun,
    /// `ESC [`, up to a letter.
    Command,
    /// `ESC ]` and others with a text, up to a bell or `ESC \`.
    Text,
    TextEnd,
    /// One more character belongs to it.
    One,
}

impl Plain {
    fn feed(&mut self, bytes: &[u8], mut line: impl FnMut(&str)) {
        for &b in bytes {
            self.state = match (self.state, b) {
                (Escape::None, 0x1b) => Escape::Begun,
                (Escape::None, b'\n') => {
                    line(&self.take());
                    Escape::None
                }
                (Escape::None, b'\r') => {
                    self.at = 0;
                    Escape::None
                }
                (Escape::None, 8) => {
                    self.at = self.at.saturating_sub(1);
                    Escape::None
                }
                (Escape::None, 0..=8 | 11..=31 | 127) => Escape::None,
                (Escape::None, _) => {
                    if self.at < self.line.len() {
                        self.line[self.at] = b;
                    } else {
                        self.line.push(b);
                    }
                    self.at += 1;
                    if self.line.len() > 16 * 1024 {
                        line(&self.take());
                    }
                    Escape::None
                }
                (Escape::Begun, b'[') => Escape::Command,
                (Escape::Begun, b']' | b'P' | b'X' | b'^' | b'_') => Escape::Text,
                (Escape::Begun, b'(' | b')' | b'*' | b'+' | b'#' | b'%' | b' ') => Escape::One,
                (Escape::Begun | Escape::One, _) => Escape::None,
                (Escape::Command, 0x40..=0x7e) => {
                    // Erase to the end of the line, which shells do while someone edits a command.
                    if b == b'K' {
                        self.line.truncate(self.at);
                    }
                    Escape::None
                }
                (Escape::Command, _) => Escape::Command,
                (Escape::Text, 7) => Escape::None,
                (Escape::Text, 0x1b) => Escape::TextEnd,
                (Escape::Text, _) => Escape::Text,
                (Escape::TextEnd, b'\\') => Escape::None,
                (Escape::TextEnd, _) => Escape::Text,
            };
        }
    }

    fn take(&mut self) -> String {
        self.at = 0;
        String::from_utf8_lossy(&std::mem::take(&mut self.line)).trim_end().to_owned()
    }
}

fn private_file(path: &Path) -> Result<File> {
    let mut options = std::fs::OpenOptions::new();
    options.create_new(true).append(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    Ok(options.open(path)?)
}

impl Core {
    pub(crate) fn start_recording(&self, node: &Node, username: &str, size: (u32, u32)) -> Result<Recorder> {
        let dir = self.log_dir();
        std::fs::create_dir_all(&dir)?;
        let (id, started) = (new_id(), Instant::now());
        let recorder = |file, sealed| Recorder {
            file,
            sealed,
            pieces: 0,
            waiting: Vec::new(),
            size: 0,
            started,
            flushed: started,
        };
        // A vault that is never written down could not open its recordings later.
        if self.settings().logs_readable || self.is_temporary() {
            let name = node.name.chars().map(|c| if c.is_alphanumeric() || c == '-' { c } else { '_' });
            let name: String = name.take(60).collect();
            let path = dir.join(format!("{name}-{}-{}.log", now(), &id[..8]));
            return Ok(recorder(private_file(&path)?, None));
        }
        let vault = self.with_vault(|v| Ok(v.id().to_owned()))?;
        let (outer, key) = (self.files_key()?, crypto::random_key()?);
        if !self.read(|doc| Ok(doc.recorded))? {
            // From now on, an older version must not save this vault and lose the key.
            self.mutate_from(Origin::Server, |doc| {
                doc.recorded = true;
                Ok(())
            })?;
        }
        let head =
            Head { version: 1, vault, key: crypto::seal(&outer, key.as_ref(), format!("{ENDING}|1|{id}").as_bytes())? };
        let mut file = private_file(&dir.join(format!("{id}.{ENDING}")))?;
        file.write_all(&[serde_json::to_vec(&head)?.as_slice(), b"\n"].concat())?;
        let mut recorder = recorder(file, Some((id, key)));
        let target = match node.host.as_str() {
            "" => String::new(),
            host => format!("{host}:{}", node.port_or_default()),
        };
        let about = About {
            node_id: node.id.clone(),
            name: node.name.clone(),
            target,
            username: username.to_owned(),
            protocol: node.protocol,
            started_at: now(),
            cols: size.0,
            rows: size.1,
        };
        recorder.piece(&Zeroizing::new(serde_json::to_vec(&about)?))?;
        Ok(recorder)
    }

    fn recording_file(&self, id: &str) -> Result<PathBuf> {
        // The id comes from the interface and becomes a part of a path.
        let good = !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
        let path = self.log_dir().join(format!("{id}.{ENDING}"));
        if good && path.is_file() { Ok(path) } else { Err(Error::NotFound("This recording".into())) }
    }

    /// `None` if it belongs to another vault.
    fn open_recording(&self, path: &Path, outer: &Key) -> Result<Option<(Reader, About)>> {
        let damaged = || Error::Invalid("This recording is damaged.".into());
        let id = path.file_stem().and_then(|s| s.to_str()).unwrap_or_default().to_owned();
        let mut file = BufReader::new(File::open(path)?);
        let mut head = Vec::new();
        (&mut file).take(4096).read_until(b'\n', &mut head)?;
        let head: Head = serde_json::from_slice(&head).map_err(|_| damaged())?;
        if head.vault != self.with_vault(|v| Ok(v.id().to_owned()))? {
            return Ok(None);
        }
        let key = crypto::open(outer, &head.key, format!("{ENDING}|1|{id}").as_bytes())?;
        let key = key.and_then(|k| <[u8; 32]>::try_from(k.as_slice()).ok()).map(Zeroizing::new);
        let Some(key) = key else { return Ok(None) };
        let mut reader = Reader { file, id, key, piece: 0 };
        let about = reader.next()?.ok_or_else(damaged)?;
        let about = serde_json::from_slice(&about).map_err(|_| damaged())?;
        Ok(Some((reader, about)))
    }

    fn recordings(&self) -> Result<Vec<(PathBuf, Reader, About)>> {
        let outer = self.files_key()?;
        let Ok(files) = std::fs::read_dir(self.log_dir()) else { return Ok(Vec::new()) };
        let paths = files.flatten().map(|f| f.path()).filter(|p| p.extension().is_some_and(|e| e == ENDING));
        // One that is damaged must not hide the others.
        let open = |p: PathBuf| self.open_recording(&p, &outer).ok().flatten().map(|(r, about)| (p, r, about));
        let mut all: Vec<_> = paths.filter_map(open).collect();
        all.sort_by_key(|(_, _, about)| std::cmp::Reverse(about.started_at));
        Ok(all)
    }

    fn flush_recordings(&self) {
        let sessions: Vec<_> = self.sessions.lock().unwrap().values().cloned().collect();
        sessions.iter().for_each(|s| s.flush_recording());
    }

    pub(crate) fn recording_call(&self, method: &str, params: &Value) -> Result<Value> {
        let text = |key: &str| params[key].as_str().unwrap_or_default();
        self.flush_recordings();
        let open = |id: &str| {
            let path = self.recording_file(id)?;
            let found = self.open_recording(&path, &self.files_key()?)?;
            found.ok_or_else(|| Error::Invalid("This recording belongs to another vault.".into()))
        };
        match method {
            "recording.list" => {
                let all = self.recordings()?.into_iter().map(|(path, reader, about)| {
                    let meta = std::fs::metadata(&path).ok();
                    let ended = meta.as_ref().and_then(|m| m.modified().ok()?.duration_since(UNIX_EPOCH).ok());
                    let mut item = json!(about);
                    item["id"] = reader.id.clone().into();
                    item["size"] = meta.map_or(0, |m| m.len()).into();
                    item["endedAt"] = ended.map_or(about.started_at, |d| d.as_secs() as i64).into();
                    item
                });
                Ok(all.collect())
            }
            "recording.read" => {
                let (mut reader, about) = open(text("id"))?;
                let from = params["piece"].as_u64().unwrap_or(1).max(1);
                while reader.piece < from {
                    if !reader.skip()? {
                        break;
                    }
                }
                // Enough for a while, and little enough to answer at once.
                let (mut events, mut size, mut over) = (Vec::new(), 0, false);
                while size < 512 * 1024 {
                    let Some(moments) = reader.moments()? else {
                        over = true;
                        break;
                    };
                    for moment in moments {
                        events.push(match moment {
                            Moment::Output(at, bytes) => {
                                size += bytes.len();
                                json!({ "at": at, "data": B64.encode(bytes) })
                            }
                            Moment::Size(at, cols, rows) => json!({ "at": at, "cols": cols, "rows": rows }),
                        });
                    }
                }
                let next = if over { Value::Null } else { reader.piece.into() };
                Ok(json!({ "about": about, "events": events, "next": next }))
            }
            "recording.search" => {
                let wanted = text("text").trim().to_lowercase();
                if wanted.is_empty() {
                    return Ok(json!({ "hits": [], "cut": false }));
                }
                let (mut hits, mut cut) = (Vec::new(), false);
                for (_, mut reader, _) in self.recordings()? {
                    let (mut plain, id) = (Plain::default(), reader.id.clone());
                    let mut look = |at: u32, line: &str| {
                        if !line.to_lowercase().contains(&wanted) {
                            return;
                        }
                        if hits.len() >= HITS {
                            cut = true;
                            return;
                        }
                        hits.push(json!({ "id": id, "at": at, "line": line.chars().take(400).collect::<String>() }));
                    };
                    let mut last = 0;
                    while let Ok(Some(moments)) = reader.moments() {
                        for moment in moments {
                            if let Moment::Output(at, bytes) = moment {
                                plain.feed(&bytes, |line| look(at, line));
                                last = at;
                            }
                        }
                    }
                    look(last, &plain.take());
                    if !self.is_unlocked() {
                        return Err(Error::Locked);
                    }
                    if cut {
                        break;
                    }
                }
                Ok(json!({ "hits": hits, "cut": cut }))
            }
            // Someone asked for a readable copy, so this one is not encrypted.
            "recording.export" => {
                let (mut reader, about) = open(text("id"))?;
                let path = PathBuf::from(text("path"));
                let mut out = std::io::BufWriter::new(File::create(&path)?);
                let cast = path.extension().is_some_and(|e| e == "cast");
                if cast {
                    let head = json!({ "version": 2, "width": about.cols.max(1), "height": about.rows.max(1),
                                       "timestamp": about.started_at, "title": about.name });
                    writeln!(out, "{head}")?;
                }
                let (mut plain, mut half) = (Plain::default(), Vec::new());
                while let Some(moments) = reader.moments()? {
                    for moment in moments {
                        match moment {
                            Moment::Output(at, bytes) if cast => {
                                // A letter can be spread over two pieces.
                                half.extend(bytes);
                                let whole = match std::str::from_utf8(&half) {
                                    Ok(text) => text.len(),
                                    Err(e) if e.error_len().is_none() => e.valid_up_to(),
                                    Err(_) => half.len(),
                                };
                                let text = String::from_utf8_lossy(&half[..whole]).into_owned();
                                half.drain(..whole);
                                writeln!(out, "{}", json!([f64::from(at) / 1000.0, "o", text]))?;
                            }
                            Moment::Size(at, cols, rows) if cast => {
                                writeln!(out, "{}", json!([f64::from(at) / 1000.0, "r", format!("{cols}x{rows}")]))?;
                            }
                            Moment::Output(_, bytes) => {
                                let mut result = Ok(());
                                plain.feed(&bytes, |line| {
                                    if result.is_ok() {
                                        result = writeln!(out, "{line}");
                                    }
                                });
                                result?;
                            }
                            Moment::Size(..) => {}
                        }
                    }
                }
                if !cast {
                    writeln!(out, "{}", plain.take())?;
                }
                out.flush()?;
                Ok(Value::Null)
            }
            "recording.delete" => {
                for id in params["ids"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                    std::fs::remove_file(self.recording_file(id)?)?;
                }
                Ok(Value::Null)
            }
            _ => Err(Error::Invalid(format!("Unknown method {method:?}."))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moments_survive_the_way_through_a_file() {
        let moments = [Moment::Output(1, b"abc".to_vec()), Moment::Size(2, 80, 24), Moment::Output(3, Vec::new())];
        let packed = pack(&moments);
        assert_eq!(unpack(&packed).unwrap(), moments);
        assert!(unpack(&packed[..packed.len() - 1]).is_none() && unpack(&[9, 0, 0, 0, 0]).is_none());
    }

    #[test]
    fn lines_are_what_a_person_saw() {
        let lines = |text: &str| {
            let (mut plain, mut out) = (Plain::default(), Vec::new());
            // One byte at a time, because output is cut anywhere.
            for b in text.bytes() {
                plain.feed(&[b], |line| out.push(line.to_owned()));
            }
            out.push(plain.take());
            out
        };
        assert_eq!(lines("\x1b[1;32mgrün\x1b[0m $ ls\r\nnext"), ["grün $ ls", "next"]);
        assert_eq!(lines("\x1b]0;title\x07a\x1b]8;;http://x\x1b\\b\x1b(Bc"), ["abc"]);
        assert_eq!(lines("10%\r20%\r\n"), ["20%", ""]);
        assert_eq!(lines("lss\x08 \x08\x1b[K -l\r\n"), ["ls -l", ""]);
    }
}
