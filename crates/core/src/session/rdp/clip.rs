//! The clipboard of a remote desktop: text, pictures and files, in both directions.
//!
//! The server may ask for what we have at any time, not only on paste. So it is given what was there when the user
//! last turned to the desktop, and nothing that was copied since. Secrets copied from the vault are left out
//! altogether. Nothing the server sends makes us read the clipboard. Text and pictures from the server go to our
//! clipboard by themselves. Files do not: they are only fetched when the user asks for them.

use std::{
    collections::{HashMap, VecDeque},
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, Ordering},
        mpsc,
    },
    time::{Duration, UNIX_EPOCH},
};

use ironrdp_cliprdr::{
    backend::{ClipboardMessage, CliprdrBackend, CliprdrBackendFactory},
    pdu::{
        ClipboardFileAttributes, ClipboardFormat, ClipboardFormatId, ClipboardFormatName,
        ClipboardGeneralCapabilityFlags as Capabilities, FileContentsFlags, FileContentsRequest, FileContentsResponse,
        FileDescriptor, FormatDataRequest, FormatDataResponse, LockDataId, OwnedFormatDataResponse,
    },
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::oneshot;
use zeroize::Zeroizing;

use crate::{
    clipboard::{Clipboard, Picture},
    error::{Error, Result},
};

const TEXT: ClipboardFormatId = ClipboardFormatId::CF_UNICODETEXT;
const PICTURE: ClipboardFormatId = ClipboardFormatId::CF_DIB;
const TEXT_LIMIT: usize = 16 * 1024 * 1024;
/// Enough for a screenshot of three large screens.
const PIXEL_LIMIT: usize = 40_000_000;
/// So many files are offered at once, those in folders included.
const FILE_LIMIT: usize = 5000;
/// A server gets at most this much of a file at a time.
const READ_LIMIT: u32 = 4 * 1024 * 1024;
/// Lists of files that the server still uses while we offer others already.
const LOCK_LIMIT: usize = 16;
/// How much of a file is asked for at a time.
const PIECE: u32 = 512 * 1024;
const PATIENCE: Duration = Duration::from_secs(60);

type Send_ = Box<dyn Fn(ClipboardMessage) + Send + Sync>;
type Report = Box<dyn Fn(Value) + Send + Sync>;

#[derive(Clone, Default)]
enum Offer {
    #[default]
    Nothing,
    Text(Arc<Zeroizing<String>>),
    Picture(Arc<Picture>),
    Files(Arc<Vec<Local>>),
}

/// A file or folder of ours that the server may read.
struct Local {
    path: PathBuf,
    descriptor: FileDescriptor,
}

/// Files that were copied on the desktop. Their contents are still there.
#[derive(Clone)]
pub struct Copied {
    pub files: Arc<Vec<FileDescriptor>>,
    lock: Option<u32>,
}

pub struct ClipboardShare {
    local: Arc<Clipboard>,
    /// Whether files may go to the server.
    files: bool,
    send: Send_,
    report: Report,
    offered: Mutex<Offer>,
    /// A digest of the last thing that was offered.
    last: Mutex<[u8; 32]>,
    /// The server has copied something since then.
    theirs: AtomicBool,
    /// A digest of the last thing taken from the server, so it is not offered straight back.
    from_server: Mutex<[u8; 32]>,
    /// The server has agreed to exchange files.
    agreed: AtomicBool,
    copied: Mutex<Option<Copied>>,
    waiting: Mutex<HashMap<u32, oneshot::Sender<Option<Vec<u8>>>>>,
    next: AtomicU32,
}

impl std::fmt::Debug for ClipboardShare {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ClipboardShare")
    }
}

impl Offer {
    fn digest(&self) -> [u8; 32] {
        let mut hash = Sha256::new();
        match self {
            Offer::Nothing => {}
            Offer::Text(text) => hash.update(text.as_bytes()),
            Offer::Picture(picture) => {
                hash.update(picture.width.to_le_bytes());
                // Whether something is see-through can get lost on the way.
                picture.pixels.as_chunks::<4>().0.iter().for_each(|p| hash.update(&p[..3]));
            }
            Offer::Files(files) => {
                for file in files.iter() {
                    hash.update(file.path.as_os_str().as_encoded_bytes());
                    hash.update([0]);
                    hash.update(file.descriptor.last_write_time.unwrap_or_default().to_le_bytes());
                }
            }
        }
        hash.finalize().into()
    }

    /// The formats of everything but files, which are announced in a way of their own.
    fn formats(&self) -> Vec<ClipboardFormat> {
        match self {
            Offer::Nothing | Offer::Files(_) => Vec::new(),
            Offer::Text(_) => vec![ClipboardFormat::new(TEXT)],
            Offer::Picture(_) => vec![ClipboardFormat::new(PICTURE)],
        }
    }

    fn message(&self) -> ClipboardMessage {
        match self {
            Offer::Files(files) => {
                ClipboardMessage::SendInitiateFileCopy(files.iter().map(|f| f.descriptor.clone()).collect())
            }
            other => ClipboardMessage::SendInitiateCopy(other.formats()),
        }
    }
}

impl ClipboardShare {
    pub fn new(local: Arc<Clipboard>, files: bool, send: Send_, report: Report) -> Arc<Self> {
        Arc::new(Self {
            local,
            files,
            send,
            report,
            offered: Mutex::default(),
            last: Mutex::default(),
            theirs: AtomicBool::new(false),
            from_server: Mutex::default(),
            agreed: AtomicBool::new(false),
            copied: Mutex::default(),
            waiting: Mutex::default(),
            next: AtomicU32::new(1),
        })
    }

    /// Reads the clipboard because the user turned to the desktop, and tells the server if there is something new.
    pub fn turn(&self) {
        if let Some(message) = self.take() {
            (self.send)(message);
        }
    }

    fn take(&self) -> Option<ClipboardMessage> {
        // Held to the end, so that two of these cannot overtake each other.
        let mut offered = self.offered.lock().unwrap();
        let found = self.look();
        let digest = found.digest();
        if matches!(found, Offer::Nothing) || digest == *self.from_server.lock().unwrap() {
            *offered = Offer::Nothing;
            return None;
        }
        let same = std::mem::replace(&mut *self.last.lock().unwrap(), digest) == digest;
        *offered = found;
        // Otherwise a look at another window would take away what was copied on the desktop itself.
        if same && self.theirs.load(Ordering::Relaxed) {
            return None;
        }
        self.theirs.store(false, Ordering::Relaxed);
        Some(offered.message())
    }

    fn look(&self) -> Offer {
        if self.files && self.agreed.load(Ordering::Relaxed) {
            let files = self.local.read_files();
            if !files.is_empty() {
                return match gather(&files) {
                    Some(files) if files.is_empty() => Offer::Nothing,
                    Some(files) => Offer::Files(Arc::new(files)),
                    None => {
                        let text =
                            format!("More than {FILE_LIMIT} files are on the clipboard. They cannot be pasted here.");
                        (self.report)(json!({ "type": "notice", "message": text }));
                        Offer::Nothing
                    }
                };
            }
        }
        let text = self.local.read_to_share();
        if !text.is_empty() {
            return if text.len() < TEXT_LIMIT { Offer::Text(Arc::new(text.into())) } else { Offer::Nothing };
        }
        match self.local.read_picture() {
            Some(p) if p.width * p.height <= PIXEL_LIMIT && !p.pixels.is_empty() => Offer::Picture(Arc::new(p)),
            _ => Offer::Nothing,
        }
    }

    fn offer(&self) -> Offer {
        self.offered.lock().unwrap().clone()
    }

    fn took(&self, offer: &Offer) {
        *self.from_server.lock().unwrap() = offer.digest();
    }

    /// The files that were last copied on the desktop.
    pub fn copied(&self) -> Result<Copied> {
        let copied = self.copied.lock().unwrap().clone();
        copied.ok_or_else(|| Error::NotFound("Files that were copied on the desktop".into()))
    }

    fn set_copied(&self, copied: Option<Copied>) {
        let count = copied.as_ref().map_or(0, |c| c.files.len());
        let folder = |f: &FileDescriptor| is_folder(f);
        let event = copied.as_ref().map(|c| {
            let top: Vec<&str> =
                c.files.iter().filter(|f| f.relative_path.is_none()).take(4).map(|f| f.name.as_str()).collect();
            let bytes: u64 = c.files.iter().filter_map(|f| f.file_size).fold(0, u64::saturating_add);
            json!({ "type": "copied", "names": top, "bytes": bytes, "count": c.files.iter().filter(|f| !folder(f)).count() })
        });
        let before = std::mem::replace(&mut *self.copied.lock().unwrap(), copied);
        if count > 0 || before.is_some() {
            (self.report)(event.unwrap_or_else(|| json!({ "type": "copied", "names": [], "bytes": 0, "count": 0 })));
        }
    }

    /// How large a file is that was copied on the desktop.
    pub async fn size(&self, copied: &Copied, index: usize) -> Result<u64> {
        let file = &copied.files[index];
        if let Some(size) = file.file_size {
            return Ok(size);
        }
        let answer = self.ask(&file.name, request(copied, index, FileContentsFlags::SIZE, 0, 8)).await?;
        Ok(u64::from_le_bytes(answer.try_into().map_err(|_| gone(&file.name))?))
    }

    /// The next piece of such a file.
    pub async fn piece(&self, copied: &Copied, index: usize, position: u64, size: u64) -> Result<Vec<u8>> {
        let name = &copied.files[index].name;
        let wanted = u32::try_from(size - position).map_or(PIECE, |rest| rest.min(PIECE));
        let piece = self.ask(name, request(copied, index, FileContentsFlags::RANGE, position, wanted)).await?;
        // More than was asked for would end up in the wrong place.
        if piece.is_empty() || piece.len() > wanted as usize { Err(gone(name)) } else { Ok(piece) }
    }

    /// Puts files that came from the desktop onto our clipboard.
    pub fn took_files(&self, paths: &[PathBuf]) -> Result<()> {
        self.local.write_files(paths)?;
        if let Some(files) = gather(paths) {
            self.took(&Offer::Files(Arc::new(files)));
        }
        Ok(())
    }

    async fn ask(&self, name: &str, mut request: FileContentsRequest) -> Result<Vec<u8>> {
        request.stream_id = self.next.fetch_add(1, Ordering::Relaxed);
        let id = request.stream_id;
        let (tx, rx) = oneshot::channel();
        self.waiting.lock().unwrap().insert(id, tx);
        (self.send)(ClipboardMessage::SendFileContentsRequest(request));
        let answer = tokio::time::timeout(PATIENCE, rx).await;
        self.waiting.lock().unwrap().remove(&id);
        answer.ok().and_then(std::result::Result::ok).flatten().ok_or_else(|| gone(name))
    }
}

fn request(copied: &Copied, index: usize, flags: FileContentsFlags, position: u64, size: u32) -> FileContentsRequest {
    let index = i32::try_from(index).unwrap_or(i32::MAX);
    FileContentsRequest { stream_id: 0, index, flags, position, requested_size: size, data_id: copied.lock }
}

fn gone(name: &str) -> Error {
    Error::Io(format!("The desktop did not hand over {name}. Copy it there again."))
}

pub fn is_folder(file: &FileDescriptor) -> bool {
    file.attributes.is_some_and(|a| a.contains(ClipboardFileAttributes::DIRECTORY))
}

/// The parts of the path that a file from the desktop has below the place it is copied to.
pub fn parts(file: &FileDescriptor) -> Vec<&str> {
    let folders = file.relative_path.as_deref().unwrap_or_default();
    folders.split('\\').filter(|p| !p.is_empty()).chain([file.name.as_str()]).collect()
}

/// Copied files, and what is in copied folders. `None` if there are too many. Links in folders are left out: they
/// could lead anywhere.
fn gather(paths: &[PathBuf]) -> Option<Vec<Local>> {
    let mut found = Vec::new();
    let mut queue: VecDeque<(PathBuf, Option<String>)> = paths.iter().rev().map(|p| (p.clone(), None)).collect();
    while let Some((path, inside)) = queue.pop_back() {
        let meta = if inside.is_none() { std::fs::metadata(&path) } else { std::fs::symlink_metadata(&path) };
        let Ok(meta) = meta else { continue };
        if !meta.is_file() && !meta.is_dir() {
            continue;
        }
        let Some(name) = path.file_name().map(|n| n.to_string_lossy().into_owned()) else { continue };
        if found.len() == FILE_LIMIT {
            return None;
        }
        if meta.is_dir() {
            let here = inside.as_ref().map_or_else(|| name.clone(), |i| format!("{i}\\{name}"));
            for child in std::fs::read_dir(&path).into_iter().flatten().flatten() {
                queue.push_back((child.path(), Some(here.clone())));
            }
        }
        let attributes =
            if meta.is_dir() { ClipboardFileAttributes::DIRECTORY } else { ClipboardFileAttributes::NORMAL };
        let mut descriptor = FileDescriptor::new(name).with_attributes(attributes);
        descriptor.relative_path = inside;
        descriptor.file_size = Some(if meta.is_dir() { 0 } else { meta.len() });
        let since = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok());
        // Windows counts in tenths of a microsecond from the year 1601.
        descriptor.last_write_time = since.map(|d| (d.as_secs() + 11_644_473_600) * 10_000_000);
        found.push(Local { path, descriptor });
    }
    Some(found)
}

fn read_piece(path: &Path, position: u64, size: u32) -> std::io::Result<Vec<u8>> {
    let mut file = std::fs::File::open(path)?;
    file.seek(SeekFrom::Start(position))?;
    let mut data = Vec::new();
    file.take(u64::from(size.min(READ_LIMIT))).read_to_end(&mut data)?;
    Ok(data)
}

fn answer(files: Option<&[Local]>, request: &FileContentsRequest) -> FileContentsResponse<'static> {
    let id = request.stream_id;
    let file = usize::try_from(request.index).ok().and_then(|i| files?.get(i)).filter(|f| !is_folder(&f.descriptor));
    let Some(file) = file else { return FileContentsResponse::new_error(id) };
    if request.flags.contains(FileContentsFlags::SIZE) {
        return match std::fs::metadata(&file.path) {
            Ok(meta) => FileContentsResponse::new_size_response(id, meta.len()),
            Err(_) => FileContentsResponse::new_error(id),
        };
    }
    match read_piece(&file.path, request.position, request.requested_size) {
        Ok(data) => FileContentsResponse::new_data_response(id, data),
        Err(_) => FileContentsResponse::new_error(id),
    }
}

// Pictures travel as the inside of a .bmp file.

/// Three bytes for each pixel, from the bottom. Every program that takes pictures at all understands that.
fn to_dib(picture: &Picture) -> Vec<u8> {
    let row = (picture.width * 3).next_multiple_of(4);
    let mut out = Vec::with_capacity(40 + row * picture.height);
    out.extend(40u32.to_le_bytes());
    out.extend((picture.width as i32).to_le_bytes());
    out.extend((picture.height as i32).to_le_bytes());
    out.extend([1, 0, 24, 0]);
    out.extend([0; 24]);
    for line in picture.pixels.chunks_exact(picture.width * 4).rev() {
        let start = out.len();
        for pixel in line.as_chunks::<4>().0 {
            // What is see-through gets a white background.
            let over = |c: u8| ((u32::from(c) * u32::from(pixel[3]) + 255 * (255 - u32::from(pixel[3]))) / 255) as u8;
            out.extend([over(pixel[2]), over(pixel[1]), over(pixel[0])]);
        }
        out.resize(start + row, 0);
    }
    out
}

fn from_dib(data: &[u8]) -> Option<Picture> {
    let word = |at: usize| Some(u32::from_le_bytes(data.get(at..at + 4)?.try_into().ok()?));
    let header = word(0)? as usize;
    let (width, height) = (word(4)? as i32, word(8)? as i32);
    let depth = u16::from_le_bytes(data.get(14..16)?.try_into().ok()?);
    let (packing, colors) = (word(16)?, word(32)? as usize);
    if !(40..=124).contains(&header) || width <= 0 || height == 0 || !matches!(depth, 24 | 32) {
        return None;
    }
    let (columns, rows) = (width as usize, height.unsigned_abs() as usize);
    if columns.checked_mul(rows)? > PIXEL_LIMIT {
        return None;
    }
    // Where the parts of a pixel are: usually blue, green, red.
    let shifts = match packing {
        0 => [16, 8, 0],
        // The masks are part of the longer headers and follow the short one.
        3 if depth == 32 => [word(40)?, word(44)?, word(48)?].map(u32::trailing_zeros),
        _ => return None,
    };
    if shifts.iter().any(|s| *s > 24) {
        return None;
    }
    let masks = if packing == 3 && header == 40 { 12 } else { 0 };
    let start = header + masks + colors.min(256) * 4;
    let bytes = usize::from(depth / 8);
    let row = (columns * bytes).next_multiple_of(4);
    let body = data.get(start..start.checked_add(row * rows)?)?;
    let mut pixels = Vec::with_capacity(columns * rows * 4);
    for y in 0..rows {
        let y = if height > 0 { rows - 1 - y } else { y };
        for pixel in body[y * row..][..columns * bytes].chunks_exact(bytes) {
            let value = u32::from_le_bytes([pixel[0], pixel[1], pixel[2], pixel.get(3).copied().unwrap_or(0)]);
            let [r, g, b] = shifts.map(|s| (value >> s) as u8);
            pixels.extend([r, g, b, 255]);
        }
    }
    Some(Picture { width: columns, height: rows, pixels })
}

pub struct Factory(pub Arc<ClipboardShare>);

impl CliprdrBackendFactory for Factory {
    fn build_cliprdr_backend(&self) -> Box<dyn CliprdrBackend> {
        Box::new(Channel { shared: self.0.clone(), asked: VecDeque::new(), locked: VecDeque::new(), reader: None })
    }
}

/// A list of files, as it was when the server asked us to keep it.
type Kept = Option<Arc<Vec<Local>>>;

#[derive(Debug)]
struct Channel {
    shared: Arc<ClipboardShare>,
    /// What was asked for. The answers come in the same order.
    asked: VecDeque<ClipboardFormatId>,
    locked: VecDeque<(u32, KeptFiles)>,
    /// Reads files, so that a slow disk does not stop the picture.
    reader: Option<mpsc::Sender<(KeptFiles, FileContentsRequest)>>,
}

#[derive(Clone)]
struct KeptFiles(Kept);

impl std::fmt::Debug for KeptFiles {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("KeptFiles")
    }
}

ironrdp_core::impl_as_any!(Channel);

impl Channel {
    fn send(&self, message: ClipboardMessage) {
        (self.shared.send)(message);
    }

    fn ask(&mut self, format: ClipboardFormatId) {
        self.asked.push_back(format);
        self.send(ClipboardMessage::SendInitiatePaste(format));
    }

    fn files(&self) -> KeptFiles {
        KeptFiles(match self.shared.offer() {
            Offer::Files(files) => Some(files),
            _ => None,
        })
    }
}

impl CliprdrBackend for Channel {
    fn temporary_directory(&self) -> &str {
        ".cliprdr"
    }

    fn client_capabilities(&self) -> Capabilities {
        Capabilities::USE_LONG_FORMAT_NAMES
            | Capabilities::STREAM_FILECLIP_ENABLED
            | Capabilities::FILECLIP_NO_FILE_PATHS
            | Capabilities::CAN_LOCK_CLIPDATA
            | Capabilities::HUGE_FILE_SUPPORT_ENABLED
    }

    fn on_ready(&mut self) {
        self.asked.clear();
        self.send(self.shared.offer().message());
    }

    fn on_request_format_list(&mut self) {
        // It is too early for files.
        self.send(ClipboardMessage::SendInitiateCopy(self.shared.offer().formats()));
    }

    fn on_process_negotiated_capabilities(&mut self, capabilities: Capabilities) {
        self.shared.agreed.store(capabilities.contains(Capabilities::STREAM_FILECLIP_ENABLED), Ordering::Relaxed);
    }

    fn on_remote_copy(&mut self, formats: &[ClipboardFormat]) {
        self.shared.theirs.store(true, Ordering::Relaxed);
        let has = |id| formats.iter().any(|f| f.id == id);
        let is_list =
            |f: &&ClipboardFormat| f.name.as_ref().is_some_and(|n| n.value() == ClipboardFormatName::FILE_LIST.value());
        let list = formats.iter().find(is_list).map(|f| f.id);
        self.shared.set_copied(None);
        // Only the names. Nothing is downloaded until the user wants it.
        if let Some(list) = list.filter(|_| self.shared.agreed.load(Ordering::Relaxed)) {
            self.send(ClipboardMessage::SendInitiatePaste(list));
        } else if has(TEXT) {
            self.ask(TEXT);
        } else if has(PICTURE) {
            self.ask(PICTURE);
        }
    }

    fn on_remote_file_list(&mut self, files: &[FileDescriptor], lock: Option<u32>) {
        let copied = Copied { files: Arc::new(files.to_vec()), lock };
        self.shared.set_copied(Some(copied).filter(|c| !c.files.is_empty()));
    }

    fn on_format_data_request(&mut self, request: FormatDataRequest) {
        let response = match self.shared.offer() {
            Offer::Text(text) if request.format == TEXT => {
                let text = Zeroizing::new(text.replace("\r\n", "\n").replace('\n', "\r\n"));
                OwnedFormatDataResponse::new_unicode_string(&text)
            }
            Offer::Picture(picture) if request.format == PICTURE => OwnedFormatDataResponse::new_data(to_dib(&picture)),
            _ => OwnedFormatDataResponse::new_error(),
        };
        self.send(ClipboardMessage::SendFormatData(response));
    }

    fn on_format_data_response(&mut self, response: FormatDataResponse<'_>) {
        let format = self.asked.pop_front();
        if response.is_error() {
            return;
        }
        if format == Some(PICTURE) {
            if let Some(picture) = from_dib(response.data()) {
                self.shared.took(&Offer::Picture(Arc::new(picture.clone())));
                let _ = self.shared.local.write_picture(picture);
            }
        } else if response.data().len() <= TEXT_LIMIT
            && let Ok(text) = response.to_unicode_string()
        {
            let text = text.trim_end_matches('\0').replace("\r\n", "\n");
            self.shared.took(&Offer::Text(Arc::new(text.clone().into())));
            let _ = self.shared.local.write(&text);
        }
    }

    fn on_file_contents_request(&mut self, request: FileContentsRequest) {
        let kept = request.data_id.and_then(|id| self.locked.iter().find(|(lock, _)| *lock == id));
        let files = kept.map_or_else(|| self.files(), |(_, files)| files.clone());
        let shared = self.shared.clone();
        let reader = self.reader.get_or_insert_with(|| {
            let (tx, rx) = mpsc::channel::<(KeptFiles, FileContentsRequest)>();
            std::thread::spawn(move || {
                for (files, request) in rx {
                    let answer = answer(files.0.as_ref().map(|f| f.as_slice()), &request);
                    (shared.send)(ClipboardMessage::SendFileContentsResponse(answer));
                }
            });
            tx
        });
        let _ = reader.send((files, request));
    }

    fn on_file_contents_response(&mut self, response: FileContentsResponse<'_>) {
        if let Some(waiting) = self.shared.waiting.lock().unwrap().remove(&response.stream_id()) {
            let _ = waiting.send((!response.is_error()).then(|| response.data().to_vec()));
        }
    }

    fn on_lock(&mut self, id: LockDataId) {
        self.locked.retain(|(lock, _)| *lock != id.0);
        self.locked.push_back((id.0, self.files()));
        if self.locked.len() > LOCK_LIMIT {
            self.locked.pop_front();
        }
    }

    fn on_unlock(&mut self, id: LockDataId) {
        self.locked.retain(|(lock, _)| *lock != id.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type Sent = Arc<Mutex<Vec<ClipboardMessage>>>;
    type Reports = Arc<Mutex<Vec<Value>>>;

    fn share() -> (Arc<Clipboard>, Arc<ClipboardShare>, Sent, Reports) {
        let local = Clipboard::in_memory();
        let (sent, reports) = (Sent::default(), Reports::default());
        let (s, r) = (sent.clone(), reports.clone());
        let send = Box::new(move |m| s.lock().unwrap().push(m));
        let shared = ClipboardShare::new(local.clone(), true, send, Box::new(move |e| r.lock().unwrap().push(e)));
        (local, shared, sent, reports)
    }

    fn picture() -> Picture {
        Picture { width: 3, height: 2, pixels: (0..24).map(|i| if i % 4 == 3 { 255 } else { i * 10 }).collect() }
    }

    #[test]
    fn a_server_that_asks_again_gets_nothing_new() {
        let (local, shared, ..) = share();
        let offered = || match shared.offer() {
            Offer::Text(text) => Some(text.to_string()),
            _ => None,
        };
        local.write("for the desktop").unwrap();
        assert_eq!(offered(), None, "nothing before the user turns to the desktop");
        assert!(shared.take().is_some());
        local.write("copied later, for something else").unwrap();
        assert_eq!(offered().as_deref(), Some("for the desktop"));
        // A password from the vault stays here even when the user turns to the desktop.
        local.write_secret(Zeroizing::new("hunter2".into()), 0).unwrap();
        assert!(shared.take().is_none());
        assert_eq!(offered(), None);
    }

    #[test]
    fn what_was_copied_on_the_desktop_survives_a_look_at_another_window() {
        let (local, shared, sent, _) = share();
        let mut channel = Factory(shared.clone()).build_cliprdr_backend();
        local.write("mine").unwrap();
        shared.turn();
        channel.on_remote_copy(&[ClipboardFormat::new(ClipboardFormatId::CF_WAVE)]);
        sent.lock().unwrap().clear();
        shared.turn();
        assert!(sent.lock().unwrap().is_empty());
        local.write("mine, too").unwrap();
        shared.turn();
        assert_eq!(sent.lock().unwrap().len(), 1);
    }

    #[test]
    fn pictures_go_both_ways() {
        assert_eq!(from_dib(&to_dib(&picture())), Some(picture()));
        let (local, shared, sent, _) = share();
        let mut channel = Factory(shared.clone()).build_cliprdr_backend();
        channel.on_remote_copy(&[ClipboardFormat::new(PICTURE)]);
        assert!(matches!(sent.lock().unwrap()[..], [ClipboardMessage::SendInitiatePaste(PICTURE)]));
        channel.on_format_data_response(OwnedFormatDataResponse::new_data(to_dib(&picture())));
        assert_eq!(local.read_picture(), Some(picture()));
        assert!(shared.take().is_none(), "it is not offered straight back");
        let other = Picture { width: 1, height: 1, pixels: vec![1, 2, 3, 255] };
        local.write_picture(other).unwrap();
        assert!(shared.take().is_some());
        channel.on_format_data_request(FormatDataRequest { format: PICTURE });
        let sent = sent.lock().unwrap();
        let Some(ClipboardMessage::SendFormatData(data)) = sent.last() else { panic!("no picture") };
        assert_eq!(data.data()[40..43], [3, 2, 1]);
    }

    #[test]
    fn broken_pictures_are_left_alone() {
        let good = to_dib(&picture());
        for end in 0..good.len() {
            assert_eq!(from_dib(&good[..end]), None);
        }
        for at in 0..40 {
            let mut bad = good.clone();
            bad[at] = 0xff;
            let _ = from_dib(&bad);
        }
    }

    #[test]
    fn only_copied_files_can_be_read() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("docs")).unwrap();
        std::fs::write(dir.path().join("docs/a.txt"), "hello").unwrap();
        std::fs::write(dir.path().join("other.txt"), "not copied").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(dir.path().join("other.txt"), dir.path().join("docs/link")).unwrap();
        let (local, shared, sent, _) = share();
        let mut channel = Factory(shared.clone()).build_cliprdr_backend();
        local.write_files(&[dir.path().join("docs")]).unwrap();
        assert!(shared.take().is_none(), "the server does not exchange files");
        channel.on_process_negotiated_capabilities(channel.client_capabilities());
        let Some(ClipboardMessage::SendInitiateFileCopy(files)) = shared.take() else { panic!("no files") };
        let names: Vec<_> = files.iter().map(|f| parts(f).join("/")).collect();
        assert_eq!(names, ["docs", "docs/a.txt"]);

        let Offer::Files(list) = shared.offer() else { panic!() };
        let ask = |index, position| FileContentsRequest {
            stream_id: 7,
            index,
            flags: FileContentsFlags::RANGE,
            position,
            requested_size: 100,
            data_id: None,
        };
        assert_eq!(answer(Some(&list), &ask(1, 1)).data(), b"ello");
        for bad in [ask(0, 0), ask(2, 0), ask(-1, 0)] {
            assert!(answer(Some(&list), &bad).is_error());
        }
        // A list that the server holds on to stays readable after something else was copied.
        channel.on_lock(LockDataId(3));
        local.write("text").unwrap();
        assert!(shared.take().is_some());
        for (lock, good) in [(Some(3), true), (None, false)] {
            sent.lock().unwrap().clear();
            channel.on_file_contents_request(FileContentsRequest { data_id: lock, ..ask(1, 0) });
            let answer = loop {
                if let Some(ClipboardMessage::SendFileContentsResponse(answer)) = sent.lock().unwrap().pop() {
                    break answer;
                }
                std::thread::yield_now();
            };
            assert_eq!(!answer.is_error(), good);
        }
    }

    #[tokio::test]
    async fn files_from_the_desktop_come_in_pieces() {
        let (_, shared, _, reports) = share();
        let mut channel = Factory(shared.clone()).build_cliprdr_backend();
        let mut file = FileDescriptor::new("big.bin");
        file.file_size = Some(u64::from(PIECE) + 3);
        channel.on_remote_file_list(&[file], Some(1));
        assert_eq!(reports.lock().unwrap()[0]["names"], json!(["big.bin"]));
        let copied = shared.copied().unwrap();
        let server = tokio::spawn({
            let shared = shared.clone();
            async move {
                for size in [PIECE as usize, 3, 4] {
                    while shared.waiting.lock().unwrap().is_empty() {
                        tokio::task::yield_now().await;
                    }
                    let id = *shared.waiting.lock().unwrap().keys().next().unwrap();
                    channel.on_file_contents_response(FileContentsResponse::new_data_response(id, vec![1; size]));
                }
            }
        });
        let size = shared.size(&copied, 0).await.unwrap();
        assert_eq!(shared.piece(&copied, 0, 0, size).await.unwrap().len(), PIECE as usize);
        assert_eq!(shared.piece(&copied, 0, u64::from(PIECE), size).await.unwrap().len(), 3);
        assert!(shared.piece(&copied, 0, u64::from(PIECE), size).await.is_err(), "more than was asked for");
        server.await.unwrap();
    }
}
