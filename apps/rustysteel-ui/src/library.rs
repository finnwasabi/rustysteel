//! The clips on disk. Titles and stars are kept in `clips.json` beside the settings, the clips themselves are not changed.
use crate::editor;
use rustysteel_common::{
    clips::{self, Mark, Note, Share},
    config::{self, Capture},
    data_dir, log,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs,
    hash::{Hash, Hasher},
    io::{self, Read, Seek, SeekFrom},
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard},
    time::UNIX_EPOCH,
};
use tauri::http::{header, Request, Response, StatusCode};
use windows::{
    core::{w, Interface, HSTRING, PCWSTR},
    Win32::{
        Foundation::{ERROR_CANCELLED, HWND, PROPERTYKEY, SIZE},
        Graphics::Gdi::{
            DeleteObject, GetDC, GetDIBits, GetObjectW, ReleaseDC, BITMAP, BITMAPINFO, BITMAPINFOHEADER, BITMAPV4HEADER, BI_BITFIELDS,
            DIB_RGB_COLORS, HBITMAP,
        },
        Storage::{EnhancedStorage::*, FileSystem::GetDiskFreeSpaceExW},
        System::Com::{CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL, COINIT_APARTMENTTHREADED},
        UI::Shell::{
            Common::COMDLG_FILTERSPEC,
            FileOpenDialog, FileSaveDialog, IFileDialog, IFileOpenDialog, IFileSaveDialog, IShellItem, IShellItemImageFactory,
            PropertiesSystem::{IPropertyStore, SHGetPropertyStoreFromParsingName, GPS_DEFAULT},
            SHCreateItemFromParsingName, FOS_ALLOWMULTISELECT, SIGDN_FILESYSPATH, SIIGBF, SIIGBF_BIGGERSIZEOK, SIIGBF_THUMBNAILONLY,
        },
        UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, PrivateExtractIconsW, HICON, ICONINFO},
    },
};

/// Most that one answer of the player carries
const PIECE: u64 = 4 << 20;

/// Changes of a note. What is missing stays as it is.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Patch {
    title: Option<String>,
    starred: Option<bool>,
    description: Option<String>,
    tags: Option<Vec<String>>,
    trimmed: Option<bool>,
    /// A site to add to `shared`
    shared: Option<String>,
    marks: Option<Vec<Mark>>,
    edit: Option<serde_json::Value>,
}

impl Patch {
    /// For a clip that was made by saving a trim
    pub fn trimmed() -> Self {
        Self {
            trimmed: Some(true),
            ..Self::default()
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Clip {
    id: String,
    path: String,
    /// File name without its ending
    name: String,
    #[serde(flatten)]
    note: Note,
    /// Milliseconds since 1970
    time: u64,
    size: u64,
    /// Recorded by SteelSeries Moments
    gg: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Details {
    seconds: f64,
    height: u32,
    fps: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Listing {
    folder: String,
    clips: Vec<Clip>,
    free: u64,
    total: u64,
    /// The most that a recording may take, in bytes
    memory: u64,
}

/// Clips by id. Only files that were listed can be read, played or deleted by the page.
#[derive(Default)]
pub struct Library {
    listed: Mutex<HashMap<String, PathBuf>>,
    /// Files that were made here. They may be in a folder that is never listed.
    made: Mutex<HashMap<String, PathBuf>>,
}

/// COM for the current thread, for as long as this value lives.
struct Com;

impl Com {
    fn new() -> windows::core::Result<Self> {
        // SAFETY: balanced by the drop below, on the same thread.
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()? };
        Ok(Self)
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        // SAFETY: matches the successful call in `new`.
        unsafe { CoUninitialize() }
    }
}

/// Drops all notes about a file.
pub fn forget(path: &Path) -> io::Result<()> {
    clips::edit(&data_dir(), path, |note| *note = Note::default())
}

/// Changes the note of a clip.
pub fn annotate(path: &Path, what: Patch) -> io::Result<()> {
    clips::edit(&data_dir(), path, |note| {
        if let Some(t) = what.title {
            note.title = t.trim().to_string();
        }
        if let Some(d) = what.description {
            note.description = d.trim().to_string();
        }
        if let Some(site) = what.shared {
            let time = std::time::SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
            note.shared.push(Share {
                site,
                time: time.as_millis() as u64,
            });
        }
        note.starred = what.starred.unwrap_or(note.starred);
        note.trimmed = what.trimmed.unwrap_or(note.trimmed);
        note.tags = what.tags.unwrap_or(std::mem::take(&mut note.tags));
        note.marks = what.marks.unwrap_or(std::mem::take(&mut note.marks));
        note.edit = what.edit.unwrap_or(std::mem::take(&mut note.edit));
        if note.edit.as_object().is_some_and(|e| e.is_empty()) {
            note.edit = serde_json::Value::Null;
        }
    })
}

pub fn id(path: &Path) -> String {
    let mut h = std::hash::DefaultHasher::new();
    path.hash(&mut h);
    format!("{:016x}", h.finish())
}

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}

/// Where our own clips are
pub fn folder(videos: &Path, config: &Capture) -> PathBuf {
    or_usual(&config.clip_dir, || rustysteel_common::home(videos))
}

/// Where the clips of SteelSeries Moments are
fn gg_folder(videos: &Path, config: &Capture) -> PathBuf {
    or_usual(&config.gg_clip_dir, || videos.join("SteelSeries Moments"))
}

fn or_usual(dir: &str, usual: impl FnOnce() -> PathBuf) -> PathBuf {
    if dir.is_empty() {
        usual()
    } else {
        // The shell does not know paths with the other kind of slash.
        PathBuf::from(dir.replace('/', "\\"))
    }
}

impl Library {
    fn known(&self) -> MutexGuard<'_, HashMap<String, PathBuf>> {
        self.listed.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn made(&self) -> MutexGuard<'_, HashMap<String, PathBuf>> {
        self.made.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn path(&self, id: &str) -> io::Result<PathBuf> {
        let found = self.known().get(id).cloned().or_else(|| self.made().get(id).cloned());
        found.ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "this clip is not in the library any more"))
    }

    /// A new file, which can be used without being listed
    pub fn add(&self, path: &Path) {
        self.made().insert(id(path), path.to_path_buf());
    }

    pub fn list(&self, videos: &Path, config: &Capture) -> Listing {
        let (own, gg) = (folder(videos, config), gg_folder(videos, config));
        let notes = clips::notes(&data_dir());
        let mut found = vec![];
        let mut known = HashMap::new();
        for (folder, is_gg) in [(&own, false), (&gg, true)] {
            if is_gg && (!config.show_gg_clips || gg == own) {
                continue;
            }
            for file in fs::read_dir(folder).into_iter().flatten().flatten() {
                let path = file.path();
                let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
                let ending = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("mp4"));
                // `.part` is a clip that is being written.
                let (true, false, Ok(meta)) = (ending, name.ends_with(".part"), file.metadata()) else {
                    continue;
                };
                let id = id(&path);
                let note = notes.get(&path.display().to_string()).cloned().unwrap_or_default();
                let time = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).unwrap_or_default();
                found.push(Clip {
                    id: id.clone(),
                    path: path.display().to_string(),
                    name,
                    note,
                    time: time.as_millis() as u64,
                    size: meta.len(),
                    gg: is_gg,
                });
                known.insert(id, path);
            }
        }
        *self.known() = known;
        found.sort_by_key(|c| std::cmp::Reverse(c.time));
        let there = own.ancestors().find(|p| p.exists()).unwrap_or(&own);
        let (mut free, mut total) = (0, 0);
        // SAFETY: the path ends with a zero and the numbers live through the call.
        let _ = unsafe { GetDiskFreeSpaceExW(PCWSTR(wide(there).as_ptr()), Some(&mut free), Some(&mut total), None) };
        Listing {
            folder: own.display().to_string(),
            clips: found,
            free,
            total,
            memory: config::memory_for_clips(),
        }
    }

    pub fn details(&self, id: &str) -> io::Result<Details> {
        let path = self.path(id)?;
        let _com = Com::new()?;
        // SAFETY: plain COM calls, the path ends with a zero.
        let store: IPropertyStore = unsafe { SHGetPropertyStoreFromParsingName(PCWSTR(wide(&path).as_ptr()), None, GPS_DEFAULT)? };
        // SAFETY: as above.
        let number = |k: &PROPERTYKEY| unsafe { store.GetValue(k).ok().and_then(|v| u64::try_from(&v).ok()) }.unwrap_or_default();
        Ok(Details {
            seconds: number(&PKEY_Media_Duration) as f64 / 1e7,
            height: number(&PKEY_Video_FrameHeight) as u32,
            fps: number(&PKEY_Video_FrameRate) as f64 / 1000.0,
        })
    }

    pub fn edit(&self, id: &str, what: Patch) -> io::Result<()> {
        annotate(&self.path(id)?, what)
    }

    /// Moves a clip to the recycle bin. Fails, instead of deleting for good, where there is no bin.
    pub fn delete(&self, id: &str) -> io::Result<()> {
        clips::recycle(&self.path(id)?)?;
        self.known().remove(id);
        self.made().remove(id);
        Ok(())
    }

    pub fn reveal(&self, id: &str) -> io::Result<()> {
        reveal(&self.path(id)?)
    }

    /// Pictures, video and sound for the page: `/thumb/<id>`, `/video/<id>`, `/peaks/<id>/<track>`, `/sound/<id>/<track>/<piece>`
    /// and `/sticker/<name>`.
    pub fn serve(&self, request: &Request<Vec<u8>>) -> Response<Vec<u8>> {
        let mut parts = request.uri().path().trim_start_matches('/').split('/');
        let (kind, id) = (parts.next().unwrap_or_default(), parts.next().unwrap_or_default());
        let mut number = || parts.next().and_then(|n| n.parse::<u32>().ok()).unwrap_or_default();
        let whole = |kind: &str, data: Vec<u8>| Response::builder().header(header::CONTENT_TYPE, kind).body(data);
        let range = request.headers().get(header::RANGE).and_then(|r| r.to_str().ok());
        let file = if kind == "sticker" { editor::sticker(id) } else { self.path(id) };
        let answer = file.and_then(|path| match kind {
            "thumb" => Ok(Response::builder()
                .header(header::CONTENT_TYPE, "image/bmp")
                .header(header::CACHE_CONTROL, "max-age=3600")
                .body(thumb(&path)?)),
            "video" => video(&path, range),
            "peaks" => Ok(whole("application/octet-stream", editor::peaks(&path, number() as usize)?)),
            "sound" => {
                let track = number() as usize;
                Ok(whole("application/octet-stream", editor::piece(&path, track, number() as i64)?))
            }
            "sticker" => Ok(whole("application/octet-stream", fs::read(&path)?)),
            _ => Err(io::Error::other("unknown address")),
        });
        let mut r = answer
            .map_err(|e| e.to_string())
            .and_then(|r| r.map_err(|e| e.to_string()))
            .unwrap_or_else(|e| {
                log!("{kind} {id}: {e}");
                let mut r = Response::new(vec![]);
                *r.status_mut() = StatusCode::NOT_FOUND;
                r
            });
        // Lets the page, and nobody else, read sound and take pictures of a video.
        let page = header::HeaderValue::from_static("http://tauri.localhost");
        r.headers_mut().insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, page);
        r
    }
}

/// Opens the folder with the file selected.
pub fn reveal(path: &Path) -> io::Result<()> {
    use std::os::windows::process::CommandExt;
    let select = format!("/select,\"{}\"", path.display());
    std::process::Command::new("explorer.exe").raw_arg(select).spawn().map(drop)
}

/// First and last byte wanted, or `None` for a range that is not in the file
fn wanted(range: Option<&str>, length: u64) -> Option<(u64, u64)> {
    let last = length.checked_sub(1)?;
    let Some(r) = range.and_then(|r| r.strip_prefix("bytes=")) else {
        return Some((0, last));
    };
    let (from, to) = r.split(',').next()?.trim().split_once('-')?;
    let (from, to) = match (from.parse::<u64>(), to.parse::<u64>()) {
        (Ok(a), Ok(b)) => (a, b.min(last)),
        (Ok(a), Err(_)) => (a, last),
        (Err(_), Ok(n)) => (length.saturating_sub(n), last),
        _ => return None,
    };
    (from <= to).then_some((from, to))
}

fn video(path: &Path, range: Option<&str>) -> io::Result<tauri::http::Result<Response<Vec<u8>>>> {
    let mut file = fs::File::open(path)?;
    let length = file.metadata()?.len();
    let Some((from, to)) = wanted(range, length) else {
        return Ok(Response::builder()
            .status(StatusCode::RANGE_NOT_SATISFIABLE)
            .header(header::CONTENT_RANGE, format!("bytes */{length}"))
            .body(vec![]));
    };
    // The player asks again for the rest, so a clip is never in memory as a whole.
    let to = to.min(from + PIECE - 1);
    let mut body = vec![0; (to - from + 1) as usize];
    file.seek(SeekFrom::Start(from))?;
    file.read_exact(&mut body)?;
    Ok(Response::builder()
        .status(StatusCode::PARTIAL_CONTENT)
        .header(header::CONTENT_TYPE, "video/mp4")
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_RANGE, format!("bytes {from}-{to}/{length}"))
        .body(body))
}

/// The picture that Explorer shows, which Windows keeps in its own cache, as a BMP file
fn thumb(path: &Path) -> io::Result<Vec<u8>> {
    picture(path, SIZE { cx: 640, cy: 360 }, SIIGBF_THUMBNAILONLY | SIIGBF_BIGGERSIZEOK)
}

/// The icon of a program, as a BMP file that can be seen through
pub fn icon(path: &str) -> io::Result<Vec<u8>> {
    let path = Path::new(path);
    if !path.is_absolute() || !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe")) {
        return Err(io::Error::other("not a program"));
    }
    // Asked for one size, Windows takes the best picture inside the program and scales it.
    let mut icons = [HICON::default()];
    let mut name = [0u16; 260];
    let path = wide(path);
    name.get_mut(..path.len())
        .ok_or_else(|| io::Error::other("path too long"))?
        .copy_from_slice(&path);
    // SAFETY: the name ends with a zero. The icon and both of its bitmaps are released here.
    unsafe {
        if PrivateExtractIconsW(&name, 0, 96, 96, Some(&mut icons), None, 0) != 1 || icons[0].is_invalid() {
            return Err(io::Error::other("no icon"));
        }
        let mut parts = ICONINFO::default();
        let got = GetIconInfo(icons[0], &mut parts);
        let _ = DestroyIcon(icons[0]);
        got?;
        // Both first, because reading one releases it.
        let (mask, picture) = (Rows::read(parts.hbmMask), Rows::read(parts.hbmColor));
        let mut picture = picture?;
        picture.see_through(mask.ok().as_ref());
        Ok(picture.bmp(true))
    }
}

fn picture(path: &Path, size: SIZE, how: SIIGBF) -> io::Result<Vec<u8>> {
    let _com = Com::new()?;
    // SAFETY: the path ends with a zero. The bitmap and the screen DC are released below, and the buffer has the size that the
    // header promises.
    unsafe {
        let item: IShellItem = SHCreateItemFromParsingName(PCWSTR(wide(path).as_ptr()), None)?;
        let picture = item.cast::<IShellItemImageFactory>()?.GetImage(size, how)?;
        Ok(Rows::read(picture)?.bmp(false))
    }
}

/// Shell extensions can return malformed or much larger images than requested.
fn bitmap_bytes(width: i32, height: i32) -> io::Result<usize> {
    let (width, height) = (usize::try_from(width).unwrap_or_default(), usize::try_from(height).unwrap_or_default());
    let pixels = width.checked_mul(height).filter(|&n| n > 0 && n <= 2048 * 2048);
    pixels
        .map(|n| n * 4)
        .ok_or_else(|| io::Error::other("preview image is too large or invalid"))
}

/// A picture in memory: rows from the bottom up, each dot as blue, green, red and alpha
struct Rows {
    wide: i32,
    high: i32,
    dots: Vec<u8>,
}

impl Rows {
    /// Releases the bitmap, too.
    fn read(picture: HBITMAP) -> io::Result<Self> {
        // SAFETY: the buffer has the size that the header promises, and the screen DC is released.
        unsafe {
            let mut b = BITMAP::default();
            let got = GetObjectW(picture.into(), size_of::<BITMAP>() as i32, Some((&raw mut b).cast()));
            let size = if got == size_of::<BITMAP>() as i32 {
                bitmap_bytes(b.bmWidth, b.bmHeight)
            } else {
                Err(io::Error::other("no bitmap"))
            };
            let size = match size {
                Ok(size) => size,
                Err(e) => {
                    let _ = DeleteObject(picture.into());
                    return Err(e);
                }
            };
            let mut dots = vec![0u8; size];
            let mut info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: b.bmWidth,
                    biHeight: b.bmHeight,
                    biPlanes: 1,
                    biBitCount: 32,
                    biSizeImage: dots.len() as u32,
                    ..Default::default()
                },
                ..Default::default()
            };
            let screen = GetDC(None);
            let to = Some(dots.as_mut_ptr().cast());
            let lines = GetDIBits(screen, picture, 0, b.bmHeight as u32, to, &mut info, DIB_RGB_COLORS);
            ReleaseDC(None, screen);
            let _ = DeleteObject(picture.into());
            if lines != b.bmHeight {
                return Err(io::Error::other("incomplete picture"));
            }
            Ok(Self {
                wide: b.bmWidth,
                high: b.bmHeight,
                dots,
            })
        }
    }

    /// Old icons have no alpha at all, which would make them invisible. Their shape is in the `mask`, where white is what is left out.
    fn see_through(&mut self, mask: Option<&Self>) {
        if self.dots.as_chunks::<4>().0.iter().any(|d| d[3] != 0) {
            return;
        }
        let mask = mask
            .filter(|m| (m.wide, m.high) == (self.wide, self.high))
            .map(|m| m.dots.as_chunks::<4>().0);
        let mut out = mask.into_iter().flatten().map(|m| m[0] != 0);
        for dot in self.dots.as_chunks_mut::<4>().0 {
            dot[3] = if out.next().unwrap_or_default() { 0 } else { 255 };
        }
    }

    /// The picture as a BMP file. With `clear` it can be seen through.
    fn bmp(&self, clear: bool) -> Vec<u8> {
        let start = 14 + size_of::<BITMAPV4HEADER>();
        let header = BITMAPV4HEADER {
            bV4Size: size_of::<BITMAPV4HEADER>() as u32,
            bV4Width: self.wide,
            bV4Height: self.high,
            bV4Planes: 1,
            bV4BitCount: 32,
            bV4V4Compression: BI_BITFIELDS,
            bV4SizeImage: self.dots.len() as u32,
            bV4RedMask: 0xff_0000,
            bV4GreenMask: 0xff00,
            bV4BlueMask: 0xff,
            bV4AlphaMask: if clear { 0xff00_0000 } else { 0 },
            bV4CSType: 0x7352_4742, // sRGB
            ..Default::default()
        };
        // SAFETY: the header is plain numbers and lives through the copy.
        let header = unsafe { std::slice::from_raw_parts((&raw const header).cast::<u8>(), size_of::<BITMAPV4HEADER>()) };
        let mut out = b"BM".to_vec();
        out.extend(((start + self.dots.len()) as u32).to_le_bytes());
        out.extend([0; 4]);
        out.extend((start as u32).to_le_bytes());
        out.extend(header);
        out.extend(&self.dots);
        out
    }
}

/// Asks where to save a video, also whether to replace one. `None` when the user does not want to.
pub fn save_as(owner: HWND, folder: &Path, name: &str) -> io::Result<Option<PathBuf>> {
    let _com = Com::new()?;
    // SAFETY: plain calls on a dialog of this thread, and all texts live through them.
    unsafe {
        let d: IFileSaveDialog = CoCreateInstance(&FileSaveDialog, None, CLSCTX_ALL)?;
        d.SetFileTypes(&[COMDLG_FILTERSPEC {
            pszName: w!("Video"),
            pszSpec: w!("*.mp4"),
        }])?;
        d.SetDefaultExtension(w!("mp4"))?;
        let free = editor::free_name(folder, name, "mp4");
        d.SetFileName(&HSTRING::from(free.file_name().unwrap_or_default()))?;
        if let Ok(f) = SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(folder), None) {
            let _ = d.SetDefaultFolder(&f);
        }
        let Some(path) = chosen(&d.cast()?, owner)? else { return Ok(None) };
        Ok(Some(path))
    }
}

/// Asks for sound files for the soundboard. None when the user does not want any.
pub fn pick_sounds(owner: HWND) -> io::Result<Vec<PathBuf>> {
    let _com = Com::new()?;
    // SAFETY: plain calls on a dialog of this thread, and all texts live through them.
    unsafe {
        let d: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL)?;
        d.SetFileTypes(&[COMDLG_FILTERSPEC {
            pszName: w!("Sound and video"),
            pszSpec: w!("*.mp3;*.m4a;*.aac;*.wav;*.flac;*.wma;*.mp4;*.mov"),
        }])?;
        d.SetOptions(d.GetOptions()? | FOS_ALLOWMULTISELECT)?;
        match d.Show(Some(owner)) {
            Err(e) if e.code() == ERROR_CANCELLED.to_hresult() => return Ok(vec![]),
            r => r?,
        }
        let all = d.GetResults()?;
        (0..all.GetCount()?).map(|i| file_of(&all.GetItemAt(i)?)).collect()
    }
}

/// # Safety
/// COM must be ready on this thread.
unsafe fn file_of(item: &IShellItem) -> io::Result<PathBuf> {
    let p = item.GetDisplayName(SIGDN_FILESYSPATH)?;
    // Copied before it is released
    let path = PathBuf::from(HSTRING::from_wide(p.as_wide()).to_os_string());
    CoTaskMemFree(Some(p.0.cast()));
    Ok(path)
}

/// Asks for a sound file.
pub fn pick_music(owner: HWND) -> io::Result<Option<PathBuf>> {
    let _com = Com::new()?;
    // SAFETY: plain calls on a dialog of this thread, and all texts live through them.
    unsafe {
        let d: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_ALL)?;
        d.SetFileTypes(&[COMDLG_FILTERSPEC {
            pszName: w!("Sound"),
            pszSpec: w!("*.mp3;*.m4a;*.aac;*.wav;*.flac;*.wma"),
        }])?;
        chosen(&d.cast()?, owner)
    }
}

/// Shows a dialog for files, and answers what was chosen.
///
/// # Safety
/// COM must be ready on this thread.
unsafe fn chosen(d: &IFileDialog, owner: HWND) -> io::Result<Option<PathBuf>> {
    match d.Show(Some(owner)) {
        Err(e) if e.code() == ERROR_CANCELLED.to_hresult() => return Ok(None),
        r => r?,
    }
    file_of(&d.GetResult()?).map(Some)
}

/// Looks whether a folder can be used, and says why not. With `create` it is for new clips: it is made, and a file is written to it.
pub fn check_folder(folder: &str, create: bool) -> io::Result<()> {
    let path = PathBuf::from(folder.replace('/', "\\"));
    let no = |why: String| Err(io::Error::other(why));
    if !path.is_absolute() {
        return no("Type the whole path, such as D:\\Clips.".into());
    }
    if let Some(root) = path.ancestors().last().filter(|r| !r.exists()) {
        return no(format!("{} is not there. Connect that drive, or choose another one.", root.display()));
    }
    if path.is_file() {
        return no("This is a file, not a folder.".into());
    }
    if !create {
        return if path.is_dir() { Ok(()) } else { no("There is no such folder.".into()) };
    }
    fs::create_dir_all(&path)?;
    let probe = path.join(format!("rustysteel-{}.tmp", std::process::id()));
    fs::write(&probe, "")?;
    fs::remove_file(probe)
}

pub fn open_folder(folder: &str) -> io::Result<()> {
    fs::create_dir_all(folder)?;
    std::process::Command::new("explorer.exe")
        .arg(HSTRING::from(folder).to_os_string())
        .spawn()
        .map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_allocation_is_bounded_before_copying_a_shell_bitmap() {
        assert_eq!(bitmap_bytes(640, 360).unwrap(), 640 * 360 * 4);
        assert_eq!(bitmap_bytes(2048, 2048).unwrap(), 16 * 1024 * 1024);
        for (width, height) in [(0, 10), (-1, 10), (10, -5), (4096, 4096), (i32::MAX, i32::MAX)] {
            assert!(bitmap_bytes(width, height).is_err());
        }
    }

    #[test]
    fn ranges() {
        assert_eq!(wanted(None, 10), Some((0, 9)));
        assert_eq!(wanted(Some("bytes=0-"), 10), Some((0, 9)));
        assert_eq!(wanted(Some("bytes=2-5"), 10), Some((2, 5)));
        assert_eq!(wanted(Some("bytes=5-99"), 10), Some((5, 9)));
        assert_eq!(wanted(Some("bytes=-3"), 10), Some((7, 9)));
        for (r, n) in [("bytes=10-", 10), ("bytes=5-2", 10), ("bytes=x", 10), ("bytes=0-", 0)] {
            assert_eq!(wanted(Some(r), n), None, "{r} of {n}");
        }
    }

    #[test]
    fn icons_without_alpha_take_their_shape_from_the_mask() {
        let rows = |dots: &[[u8; 4]]| Rows {
            wide: dots.len() as i32,
            high: 1,
            dots: dots.concat(),
        };
        let alpha = |r: &Rows| r.dots.chunks(4).map(|d| d[3]).collect::<Vec<_>>();
        let mask = rows(&[[0; 4], [255, 255, 255, 0]]);
        let mut old = rows(&[[1, 2, 3, 0], [4, 5, 6, 0]]);
        old.see_through(Some(&mask));
        assert_eq!(alpha(&old), [255, 0]);
        let mut alone = rows(&[[1, 2, 3, 0], [4, 5, 6, 0]]);
        alone.see_through(Some(&rows(&[[255; 4]])));
        assert_eq!(alpha(&alone), [255, 255], "a mask of another size says nothing");
        let mut new = rows(&[[1, 2, 3, 0], [4, 5, 6, 9]]);
        new.see_through(Some(&mask));
        assert_eq!(alpha(&new), [0, 9]);
        let file = new.bmp(true);
        assert_eq!(&file[..2], b"BM");
        assert_eq!(file.len(), u32::from_le_bytes(file[2..6].try_into().unwrap()) as usize);
        assert_eq!(&file[file.len() - 8..], &new.dots[..]);
    }

    #[test]
    fn a_folder_for_clips_is_made_or_refused() {
        let dir = std::env::temp_dir().join(format!("rustysteel-folder-{}", std::process::id()));
        let inside = dir.join("a").join("b");
        let ask = |p: &Path, create| check_folder(&p.display().to_string(), create);
        assert!(ask(&inside, false).is_err());
        assert!(!dir.exists());
        ask(&inside, true).unwrap();
        ask(&inside, false).unwrap();
        assert_eq!(fs::read_dir(&inside).unwrap().count(), 0, "the trial file is gone");
        fs::write(dir.join("file"), "").unwrap();
        for create in [false, true] {
            assert!(ask(&dir.join("file"), create).is_err());
            assert!(check_folder("Clips", create).is_err());
        }
        let free = ('A'..='Z').map(|c| format!("{c}:\\")).find(|d| !Path::new(d).exists());
        if let Some(drive) = free {
            let e = check_folder(&format!("{drive}x/y"), true).unwrap_err().to_string();
            assert!(e.starts_with(&drive), "{e}");
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn lists_only_finished_clips_and_serves_only_listed_files() {
        let videos = std::env::temp_dir().join(format!("rustysteel-library-{}", std::process::id()));
        let own = videos.join("RustySteel");
        let gg = videos.join("SteelSeries Moments");
        for d in [&own, &gg] {
            fs::create_dir_all(d).unwrap();
        }
        for f in [
            own.join("Game 1.mp4"),
            own.join("Game 2.part.mp4"),
            own.join("note.txt"),
            gg.join("Old.mp4"),
        ] {
            fs::write(f, "0123456789").unwrap();
        }
        let library = Library::default();
        let mut config = Capture::default();
        let names = |l: &Listing| {
            let mut n: Vec<_> = l.clips.iter().map(|c| (c.name.clone(), c.gg)).collect();
            n.sort();
            n
        };
        let all = library.list(&videos, &config);
        assert_eq!(names(&all), [("Game 1".into(), false), ("Old".into(), true)]);
        assert!(all.free > 0 && all.total > all.free);
        let get = |id: &str| {
            library.serve(
                &Request::builder()
                    .uri(format!("clip://localhost/video/{id}"))
                    .header("range", "bytes=2-4")
                    .body(vec![])
                    .unwrap(),
            )
        };
        let r = get(&all.clips[0].id);
        assert_eq!((r.status(), r.body().as_slice()), (StatusCode::PARTIAL_CONTENT, b"234".as_slice()));
        assert_eq!(get("../../note.txt").status(), StatusCode::NOT_FOUND);
        assert!(library.edit("nothing", Patch::default()).is_err());
        let moved = videos.join("Moved");
        fs::rename(&gg, &moved).unwrap();
        assert_eq!(names(&library.list(&videos, &config)), [("Game 1".into(), false)]);
        config.gg_clip_dir = moved.display().to_string().replace('\\', "/");
        assert_eq!(names(&library.list(&videos, &config)), names(&all));
        config.show_gg_clips = false;
        assert_eq!(names(&library.list(&videos, &config)), [("Game 1".into(), false)]);
        fs::remove_dir_all(videos).unwrap();
    }
}
