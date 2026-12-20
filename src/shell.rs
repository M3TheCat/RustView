//! Alles, was direkt mit der Windows-Shell spricht: Dateioperationen, Zwischenablage,
//! Symbole, Laufwerke, Eigenschaften-Dialoge und das klassische Kontextmenü.

use std::cell::RefCell;
use std::ffi::OsString;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Sender, channel};

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows::Win32::System::Memory::*;
use windows::Win32::System::Ole::*;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{GUID, HSTRING, Interface, PCSTR, PCWSTR, PWSTR, Result as WinResult, w};

pub fn wide(s: impl AsRef<std::ffi::OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain(Some(0)).collect()
}

fn from_wide(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

fn hs(p: &Path) -> HSTRING {
    HSTRING::from(p.as_os_str())
}

/// Initialisiert COM für den aktuellen Thread (Shell-Objekte verlangen STA).
pub fn init_com() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
    }
}

pub fn init_process() {
    unsafe {
        let _ = SetCurrentProcessExplicitAppUserModelID(w!("RustExplorer.Dateimanager"));
        // Dunkle Win32-Menüs (uxtheme-Ordinal 135, SetPreferredAppMode). Nicht dokumentiert,
        // fehlt die Funktion, bleiben die Menüs einfach hell.
        if let Ok(ux) = LoadLibraryW(w!("uxtheme.dll"))
            && let Some(f) = GetProcAddress(ux, PCSTR(135 as *const u8))
        {
            let set_mode: unsafe extern "system" fn(i32) -> i32 = std::mem::transmute(f);
            set_mode(2);
        }
    }
}

/// Dunkler Fensterhintergrund, damit vor dem ersten Bild nichts weiß aufblitzt.
pub fn set_window_background(hwnd: HWND, [r, g, b]: [u8; 3]) {
    let color = COLORREF(u32::from_le_bytes([r, g, b, 0]));
    unsafe {
        let brush = CreateSolidBrush(color);
        SetClassLongPtrW(hwnd, GCLP_HBRBACKGROUND, brush.0 as isize);
        let _ = InvalidateRect(Some(hwnd), None, true);
    }
}

// ---------------------------------------------------------------- Dateioperationen

#[derive(Clone, Debug)]
pub enum FileOp {
    Copy(Vec<PathBuf>, PathBuf),
    Move(Vec<PathBuf>, PathBuf),
    Recycle(Vec<PathBuf>),
    Delete(Vec<PathBuf>),
    Rename(Vec<(PathBuf, String)>),
    NewFolder(PathBuf, String),
    NewFile(PathBuf, String),
}

/// Führt eine Operation über `IFileOperation` aus. Fortschritt, Konfliktabfragen und
/// UAC-Nachfragen zeigt Windows selbst an. `Ok(false)` heißt: vom Benutzer abgebrochen.
pub fn run_file_op(op: &FileOp) -> Result<bool, String> {
    unsafe { run_file_op_inner(op) }.or_else(|e| {
        const CANCELLED: [u32; 2] = [0x8027_0000, 0x8007_04C7];
        if CANCELLED.contains(&(e.code().0 as u32)) { Ok(false) } else { Err(e.message()) }
    })
}

unsafe fn run_file_op_inner(op: &FileOp) -> WinResult<bool> {
    const ALLOW_UNDO: u32 = 0x40;
    const RENAME_ON_COLLISION: u32 = 0x8;
    const NO_CONFIRMATION: u32 = 0x10;
    const NO_CONFIRM_MKDIR: u32 = 0x200;
    const WANT_NUKE_WARNING: u32 = 0x4000;
    const SHOW_ELEVATION: u32 = 0x4_0000;
    const RECYCLE_ON_DELETE: u32 = 0x8_0000;
    const ADD_UNDO: u32 = 0x2000_0000;

    unsafe {
        let item = |p: &Path| -> WinResult<IShellItem> { SHCreateItemFromParsingName(&hs(p), None) };
        let fo: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
        let mut flags = NO_CONFIRM_MKDIR | SHOW_ELEVATION;
        match op {
            FileOp::Copy(src, dest) => {
                flags |= ALLOW_UNDO | ADD_UNDO;
                // Kopie in denselben Ordner: "Datei - Kopie" statt Überschreiben-Frage.
                if src.iter().all(|s| s.parent() == Some(dest.as_path())) {
                    flags |= RENAME_ON_COLLISION;
                }
                let d = item(dest)?;
                for s in src {
                    fo.CopyItem(&item(s)?, &d, PCWSTR::null(), None)?;
                }
            }
            FileOp::Move(src, dest) => {
                flags |= ALLOW_UNDO | ADD_UNDO;
                let d = item(dest)?;
                for s in src {
                    fo.MoveItem(&item(s)?, &d, PCWSTR::null(), None)?;
                }
            }
            FileOp::Recycle(src) => {
                // Warnt weiterhin, falls etwas nicht in den Papierkorb passt.
                flags |= ALLOW_UNDO | ADD_UNDO | RECYCLE_ON_DELETE | NO_CONFIRMATION | WANT_NUKE_WARNING;
                for s in src {
                    fo.DeleteItem(&item(s)?, None)?;
                }
            }
            FileOp::Delete(src) => {
                flags |= NO_CONFIRMATION; // Die Rückfrage stellt die Oberfläche.
                for s in src {
                    fo.DeleteItem(&item(s)?, None)?;
                }
            }
            FileOp::Rename(list) => {
                flags |= ALLOW_UNDO | ADD_UNDO;
                for (p, new) in list {
                    fo.RenameItem(&item(p)?, &HSTRING::from(new.as_str()), None)?;
                }
            }
            FileOp::NewFolder(dir, name) => {
                flags |= ALLOW_UNDO | ADD_UNDO;
                fo.NewItem(&item(dir)?, FILE_ATTRIBUTE_DIRECTORY.0, &HSTRING::from(name.as_str()), PCWSTR::null(), None)?;
            }
            FileOp::NewFile(dir, name) => {
                flags |= ALLOW_UNDO | ADD_UNDO;
                fo.NewItem(&item(dir)?, FILE_ATTRIBUTE_NORMAL.0, &HSTRING::from(name.as_str()), PCWSTR::null(), None)?;
            }
        }
        fo.SetOperationFlags(FILEOPERATION_FLAGS(flags))?;
        fo.PerformOperations()?;
        Ok(!fo.GetAnyOperationsAborted()?.as_bool())
    }
}

// ---------------------------------------------------------------- Zwischenablage

const CF_UNICODETEXT: u32 = 13;
const CF_HDROP: u32 = 15;

struct Clipboard;
impl Clipboard {
    fn open(owner: HWND) -> Option<Self> {
        // Andere Programme halten die Zwischenablage oft kurz offen.
        for _ in 0..10 {
            if unsafe { OpenClipboard(Some(owner)) }.is_ok() {
                return Some(Clipboard);
            }
            std::thread::sleep(std::time::Duration::from_millis(8));
        }
        None
    }
}
impl Drop for Clipboard {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseClipboard();
        }
    }
}

fn drop_effect_format() -> u32 {
    unsafe { RegisterClipboardFormatW(w!("Preferred DropEffect")) }
}

unsafe fn put_clipboard(format: u32, bytes: &[u8]) -> bool {
    unsafe {
        let Ok(mem) = GlobalAlloc(GMEM_MOVEABLE, bytes.len()) else { return false };
        let ptr = GlobalLock(mem) as *mut u8;
        if ptr.is_null() {
            return false;
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr, bytes.len());
        let _ = GlobalUnlock(mem);
        SetClipboardData(format, Some(HANDLE(mem.0))).is_ok()
    }
}

/// Legt Dateien so ab, dass auch der echte Explorer sie einfügen kann.
pub fn clipboard_set_files(owner: HWND, paths: &[PathBuf], cut: bool) -> bool {
    let mut data: Vec<u8> = Vec::new();
    // DROPFILES: Offset der Liste, Punkt, fNC, fWide
    data.extend(20u32.to_le_bytes());
    data.extend([0u8; 12]);
    data.extend(1u32.to_le_bytes());
    for p in paths {
        for c in p.as_os_str().encode_wide().chain(Some(0)) {
            data.extend(c.to_le_bytes());
        }
    }
    data.extend([0, 0]);
    let Some(_cb) = Clipboard::open(owner) else { return false };
    unsafe {
        if EmptyClipboard().is_err() {
            return false;
        }
        let effect: u32 = if cut { 2 } else { 5 };
        put_clipboard(CF_HDROP, &data) && put_clipboard(drop_effect_format(), &effect.to_le_bytes())
    }
}

/// Dateien aus der Zwischenablage und ob sie ausgeschnitten wurden.
pub fn clipboard_files(owner: HWND) -> Option<(Vec<PathBuf>, bool)> {
    if !clipboard_has_files() {
        return None;
    }
    let _cb = Clipboard::open(owner)?;
    unsafe {
        let drop = HDROP(GetClipboardData(CF_HDROP).ok()?.0);
        let n = DragQueryFileW(drop, u32::MAX, None);
        let mut files = Vec::with_capacity(n as usize);
        for i in 0..n {
            let len = DragQueryFileW(drop, i, None) as usize;
            let mut buf = vec![0u16; len + 1];
            DragQueryFileW(drop, i, Some(&mut buf));
            files.push(PathBuf::from(OsString::from_wide(&buf[..len])));
        }
        let mut cut = false;
        if let Ok(h) = GetClipboardData(drop_effect_format()) {
            let g = HGLOBAL(h.0);
            let p = GlobalLock(g) as *const u32;
            if !p.is_null() {
                cut = p.read_unaligned() & 2 != 0;
                let _ = GlobalUnlock(g);
            }
        }
        Some((files, cut))
    }
}

pub fn clipboard_has_files() -> bool {
    unsafe { IsClipboardFormatAvailable(CF_HDROP).is_ok() }
}

/// Ändert sich bei jeder Änderung der Zwischenablage.
pub fn clipboard_sequence() -> u32 {
    unsafe { GetClipboardSequenceNumber() }
}

pub fn clipboard_clear(owner: HWND) {
    if let Some(_cb) = Clipboard::open(owner) {
        unsafe {
            let _ = EmptyClipboard();
        }
    }
}

pub fn clipboard_text(owner: HWND) -> Option<String> {
    let _cb = Clipboard::open(owner)?;
    unsafe {
        let g = HGLOBAL(GetClipboardData(CF_UNICODETEXT).ok()?.0);
        let p = GlobalLock(g) as *const u16;
        if p.is_null() {
            return None;
        }
        let max = GlobalSize(g) / 2;
        let s = from_wide(std::slice::from_raw_parts(p, max));
        let _ = GlobalUnlock(g);
        Some(s)
    }
}

// ---------------------------------------------------------------- Symbole und Namen

pub struct RgbaImage {
    pub size: [usize; 2],
    /// Premultiplied RGBA
    pub data: Vec<u8>,
}

/// Holt Miniaturansicht oder Dateisymbol in der gewünschten Pixelgröße.
pub fn load_image(path: &Path, px: i32, icon_only: bool) -> Option<RgbaImage> {
    unsafe {
        let f: IShellItemImageFactory = SHCreateItemFromParsingName(&hs(path), None).ok()?;
        let flags = if icon_only { SIIGBF_ICONONLY } else { SIIGBF_RESIZETOFIT };
        let size = SIZE { cx: px, cy: px };
        // Die Shell lehnt bei gleichzeitigen Anfragen gelegentlich ab: kurz warten und
        // wiederholen, zuletzt wenigstens das einfache Symbol nehmen.
        let hbm = (0..4)
            .find_map(|i| {
                std::thread::sleep(std::time::Duration::from_millis(i * 60));
                f.GetImage(size, flags).ok()
            })
            .or_else(|| f.GetImage(size, SIIGBF_ICONONLY).ok())?;
        let img = bitmap_to_rgba(hbm);
        let _ = DeleteObject(HGDIOBJ(hbm.0));
        img
    }
}

unsafe fn bitmap_to_rgba(hbm: HBITMAP) -> Option<RgbaImage> {
    unsafe {
        let mut bm = BITMAP::default();
        let n = GetObjectW(HGDIOBJ(hbm.0), size_of::<BITMAP>() as i32, Some(&mut bm as *mut _ as *mut _));
        if n == 0 || bm.bmWidth <= 0 || bm.bmHeight <= 0 {
            return None;
        }
        let (w, h) = (bm.bmWidth, bm.bmHeight);
        let mut info = BITMAPINFO::default();
        info.bmiHeader = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        };
        let mut data = vec![0u8; (w * h * 4) as usize];
        let dc = GetDC(None);
        let lines = GetDIBits(dc, hbm, 0, h as u32, Some(data.as_mut_ptr() as *mut _), &mut info, DIB_RGB_COLORS);
        ReleaseDC(None, dc);
        if lines == 0 {
            return None;
        }
        let opaque = data.chunks_exact(4).all(|p| p[3] == 0);
        for p in data.chunks_exact_mut(4) {
            p.swap(0, 2);
            if opaque {
                p[3] = 255;
            }
        }
        Some(RgbaImage { size: [w as usize, h as usize], data })
    }
}

/// Typbezeichnung wie in der Spalte "Typ", z. B. "Textdokument".
pub fn type_name(ext: &str) -> String {
    let name = wide(if ext.is_empty() { "datei".to_owned() } else { format!("datei.{ext}") });
    let mut sfi = SHFILEINFOW::default();
    unsafe {
        SHGetFileInfoW(
            PCWSTR(name.as_ptr()),
            FILE_ATTRIBUTE_NORMAL,
            Some(&mut sfi),
            size_of::<SHFILEINFOW>() as u32,
            SHGFI_TYPENAME | SHGFI_USEFILEATTRIBUTES,
        );
    }
    let s = from_wide(&sfi.szTypeName);
    if s.is_empty() { "Datei".into() } else { s }
}

/// Lokalisierter Anzeigename eines Ordners ("C:\Users" -> "Benutzer").
pub fn display_name(path: &Path) -> Option<String> {
    let name = wide(path);
    let mut sfi = SHFILEINFOW::default();
    let ok = unsafe {
        SHGetFileInfoW(
            PCWSTR(name.as_ptr()),
            FILE_FLAGS_AND_ATTRIBUTES(0),
            Some(&mut sfi),
            size_of::<SHFILEINFOW>() as u32,
            SHGFI_DISPLAYNAME,
        )
    };
    let s = from_wide(&sfi.szDisplayName);
    (ok != 0 && !s.is_empty()).then_some(s)
}

pub fn compare_natural(a: &[u16], b: &[u16]) -> std::cmp::Ordering {
    // Beide Puffer sind nullterminiert (siehe `wide`).
    unsafe { StrCmpLogicalW(PCWSTR(a.as_ptr()), PCWSTR(b.as_ptr())) }.cmp(&0)
}

/// FILETIME -> [Jahr, Monat, Tag, Stunde, Minute] in Ortszeit.
pub fn local_time(filetime: u64) -> Option<[u16; 5]> {
    if filetime == 0 {
        return None;
    }
    let ft = FILETIME { dwLowDateTime: filetime as u32, dwHighDateTime: (filetime >> 32) as u32 };
    let (mut utc, mut loc) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    unsafe {
        FileTimeToSystemTime(&ft, &mut utc).ok()?;
        SystemTimeToTzSpecificLocalTime(None, &utc, &mut loc).ok()?;
    }
    Some([loc.wYear, loc.wMonth, loc.wDay, loc.wHour, loc.wMinute])
}

// ---------------------------------------------------------------- Laufwerke und bekannte Ordner

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum DriveKind {
    Fixed,
    Removable,
    Network,
    Cd,
}

#[derive(Clone, Debug)]
pub struct Drive {
    pub root: PathBuf,
    pub name: String,
    pub kind: DriveKind,
    pub total: u64,
    pub free: u64,
}

pub fn drive_mask() -> u32 {
    unsafe { GetLogicalDrives() }
}

pub fn drives() -> Vec<Drive> {
    let mask = drive_mask();
    let mut out = Vec::new();
    for i in 0..26u8 {
        if mask & (1 << i) == 0 {
            continue;
        }
        let letter = (b'A' + i) as char;
        let root = format!("{letter}:\\");
        let h = HSTRING::from(root.as_str());
        let kind = match unsafe { GetDriveTypeW(&h) } {
            2 => DriveKind::Removable,
            4 => DriveKind::Network,
            5 => DriveKind::Cd,
            _ => DriveKind::Fixed,
        };
        let mut label = [0u16; 261];
        let (mut total, mut free) = (0, 0);
        unsafe {
            let _ = GetVolumeInformationW(&h, Some(&mut label), None, None, None, None);
            let _ = GetDiskFreeSpaceExW(&h, Some(&mut free), Some(&mut total), None);
        }
        let mut label = from_wide(&label);
        if label.is_empty() {
            label = match kind {
                DriveKind::Fixed => "Lokaler Datenträger",
                DriveKind::Removable => "Wechseldatenträger",
                DriveKind::Network => "Netzlaufwerk",
                DriveKind::Cd => "CD-Laufwerk",
            }
            .into();
        }
        out.push(Drive { root: root.into(), name: format!("{label} ({letter}:)"), kind, total, free });
    }
    out
}

fn known_folder(id: &GUID) -> Option<PathBuf> {
    unsafe {
        let p: PWSTR = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let path = PathBuf::from(OsString::from_wide(p.as_wide()));
        CoTaskMemFree(Some(p.0 as *const _));
        Some(path)
    }
}

/// Standardordner des Benutzers mit deutschem Namen und Symbolzeichen.
pub fn user_folders() -> Vec<(PathBuf, &'static str, char)> {
    [
        (&FOLDERID_Desktop, "Desktop", '\u{E7F4}'),
        (&FOLDERID_Downloads, "Downloads", '\u{E896}'),
        (&FOLDERID_Documents, "Dokumente", '\u{E8A5}'),
        (&FOLDERID_Pictures, "Bilder", '\u{E8B9}'),
        (&FOLDERID_Music, "Musik", '\u{EC4F}'),
        (&FOLDERID_Videos, "Videos", '\u{E714}'),
    ]
    .into_iter()
    .filter_map(|(id, name, glyph)| Some((known_folder(id)?, name, glyph)))
    .collect()
}

/// Zuletzt verwendete Dateien: löst die Verknüpfungen im "Recent"-Ordner auf.
pub fn recent_files(max: usize) -> Vec<PathBuf> {
    let Some(dir) = known_folder(&FOLDERID_Recent) else { return vec![] };
    let mut links: Vec<_> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x.eq_ignore_ascii_case("lnk")))
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    links.sort_by(|a, b| b.0.cmp(&a.0));
    let mut out: Vec<PathBuf> = Vec::new();
    for (_, l) in links.into_iter().take(150) {
        if let Some(t) = resolve_link(&l)
            && !t.as_os_str().to_string_lossy().starts_with("\\\\")
            && t.is_file()
            && !out.contains(&t)
        {
            out.push(t);
            if out.len() >= max {
                break;
            }
        }
    }
    out
}

pub fn resolve_link(link: &Path) -> Option<PathBuf> {
    unsafe {
        let sl: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        sl.cast::<IPersistFile>().ok()?.Load(&hs(link), STGM_READ).ok()?;
        let mut buf = [0u16; 1024];
        sl.GetPath(&mut buf, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32).ok()?;
        let s = from_wide(&buf);
        (!s.is_empty()).then(|| PathBuf::from(s))
    }
}

// ---------------------------------------------------------------- Mauszeiger und Drag-and-drop

/// Mausposition in Pixeln relativ zum Fensterinhalt.
pub fn cursor_in_client(hwnd: HWND) -> Option<(f32, f32)> {
    let mut p = POINT::default();
    unsafe {
        GetCursorPos(&mut p).ok()?;
        ScreenToClient(hwnd, &mut p).ok().ok()?;
    }
    Some((p.x as f32, p.y as f32))
}

struct Pidls(Vec<*mut ITEMIDLIST>);
impl Drop for Pidls {
    fn drop(&mut self) {
        for p in &self.0 {
            unsafe { CoTaskMemFree(Some(*p as *const _)) };
        }
    }
}

unsafe fn item_array(paths: &[PathBuf]) -> WinResult<IShellItemArray> {
    unsafe {
        let mut pidls = Pidls(vec![]);
        for p in paths {
            let mut id = std::ptr::null_mut();
            SHParseDisplayName(&hs(p), None, &mut id, 0, None)?;
            pidls.0.push(id);
        }
        let list: Vec<*const ITEMIDLIST> = pidls.0.iter().map(|p| *p as *const _).collect();
        SHCreateShellItemArrayFromIDLists(&list)
    }
}

/// Startet echtes Windows-Drag-and-drop in andere Programme. Blockiert bis zum Loslassen.
pub fn drag_out(hwnd: HWND, paths: &[PathBuf]) {
    unsafe {
        if let Ok(arr) = item_array(paths)
            && let Ok(data) = arr.BindToHandler::<_, IDataObject>(None, &BHID_DataObject)
        {
            let _ = SHDoDragDrop(Some(hwnd), &data, None, DROPEFFECT_COPY | DROPEFFECT_MOVE | DROPEFFECT_LINK);
        }
    }
}

// ---------------------------------------------------------------- Shell-Thread

type Job = Box<dyn FnOnce(HWND) + Send>;

/// Eigener Thread mit verstecktem Fenster für alles, was Dialoge oder Menüs zeigt,
/// damit die Oberfläche währenddessen weiterläuft.
pub struct ShellThread {
    tx: Sender<Job>,
    tid: u32,
}

thread_local! {
    static MENU: RefCell<Option<IContextMenu>> = const { RefCell::new(None) };
}

unsafe extern "system" fn menu_wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if matches!(msg, WM_INITMENUPOPUP | WM_DRAWITEM | WM_MEASUREITEM | WM_MENUCHAR) {
            let menu = MENU.with(|m| m.borrow().clone());
            if let Some(m) = menu {
                if let Ok(m3) = m.cast::<IContextMenu3>() {
                    let mut res = LRESULT(0);
                    if m3.HandleMenuMsg2(msg, wp, lp, Some(&mut res)).is_ok() {
                        return if msg == WM_MENUCHAR { res } else { LRESULT(1) };
                    }
                } else if let Ok(m2) = m.cast::<IContextMenu2>()
                    && m2.HandleMenuMsg(msg, wp, lp).is_ok()
                {
                    return LRESULT(1);
                }
            }
        }
        DefWindowProcW(hwnd, msg, wp, lp)
    }
}

impl ShellThread {
    pub fn start() -> Self {
        let (tx, rx) = channel::<Job>();
        let (ready_tx, ready_rx) = channel();
        std::thread::spawn(move || unsafe {
            let _ = OleInitialize(None);
            let inst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
            let class = WNDCLASSW {
                lpfnWndProc: Some(menu_wndproc),
                hInstance: inst,
                lpszClassName: w!("RustExplorerShell"),
                ..Default::default()
            };
            RegisterClassW(&class);
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW,
                w!("RustExplorerShell"),
                w!(""),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(inst),
                None,
            )
            .unwrap_or_default();
            let mut msg = MSG::default();
            let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
            let _ = ready_tx.send(GetCurrentThreadId());
            while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                while let Ok(job) = rx.try_recv() {
                    job(hwnd);
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        });
        Self { tx, tid: ready_rx.recv().unwrap_or(0) }
    }

    fn run(&self, job: impl FnOnce(HWND) + Send + 'static) {
        if self.tx.send(Box::new(job)).is_ok() {
            unsafe {
                let _ = PostThreadMessageW(self.tid, WM_APP, WPARAM(0), LPARAM(0));
            }
        }
    }

    /// Öffnet eine Datei mit dem Standardprogramm.
    pub fn open(&self, path: PathBuf) {
        self.run(move |_| {
            let dir = path.parent().map(|p| p.to_path_buf()).unwrap_or_default();
            execute(&hs(&path), None, &hs(&dir));
        });
    }

    pub fn open_with(&self, path: PathBuf) {
        self.run(move |hwnd| unsafe {
            let file = hs(&path);
            let info = OPENASINFO {
                pcszFile: PCWSTR(file.as_ptr()),
                pcszClass: PCWSTR::null(),
                oaifInFlags: OAIF_ALLOW_REGISTRATION | OAIF_EXEC,
            };
            let _ = SHOpenWithDialog(Some(hwnd), &info);
        });
    }

    /// Windows Terminal im Ordner, sonst PowerShell.
    pub fn terminal(&self, dir: PathBuf) {
        self.run(move |_| {
            use std::os::windows::process::CommandExt;
            let wt = std::process::Command::new("wt.exe").arg("-d").arg(&dir).spawn();
            if wt.is_err() {
                const CREATE_NEW_CONSOLE: u32 = 0x10;
                let _ = std::process::Command::new("powershell.exe")
                    .current_dir(&dir)
                    .creation_flags(CREATE_NEW_CONSOLE)
                    .spawn();
            }
        });
    }

    pub fn properties(&self, paths: Vec<PathBuf>) {
        self.run(move |hwnd| unsafe {
            if let [one] = paths.as_slice() {
                let _ = SHObjectProperties(Some(hwnd), SHOP_FILEPATH, &hs(one), PCWSTR::null());
            } else if let Ok(arr) = item_array(&paths)
                && let Ok(data) = arr.BindToHandler::<_, IDataObject>(None, &BHID_DataObject)
            {
                let _ = SHMultiFileProperties(&data, 0);
            }
        });
    }

    /// Das klassische Windows-Kontextmenü an der Mausposition.
    pub fn native_menu(&self, paths: Vec<PathBuf>) {
        self.run(move |hwnd| unsafe {
            let _ = show_native_menu(hwnd, &paths);
            MENU.with(|m| *m.borrow_mut() = None);
        });
    }
}

fn execute(file: &HSTRING, params: Option<&HSTRING>, dir: &HSTRING) {
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: params.map_or(PCWSTR::null(), |p| PCWSTR(p.as_ptr())),
        lpDirectory: PCWSTR(dir.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    unsafe {
        let _ = ShellExecuteExW(&mut info);
    }
}

unsafe fn show_native_menu(hwnd: HWND, paths: &[PathBuf]) -> WinResult<()> {
    unsafe {
        let menu: IContextMenu = item_array(paths)?.BindToHandler(None, &BHID_SFUIObject)?;
        let hmenu = CreatePopupMenu()?;
        menu.QueryContextMenu(hmenu, 0, 1, 0x7FFF, CMF_NORMAL).ok()?;
        MENU.with(|m| *m.borrow_mut() = Some(menu.clone()));
        let mut p = POINT::default();
        GetCursorPos(&mut p)?;
        let _ = SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenuEx(hmenu, (TPM_RETURNCMD | TPM_RIGHTBUTTON).0, p.x, p.y, hwnd, None).0;
        if cmd > 0 {
            let verb = (cmd - 1) as usize;
            let info = CMINVOKECOMMANDINFOEX {
                cbSize: size_of::<CMINVOKECOMMANDINFOEX>() as u32,
                fMask: 0x4000 | 0x2000_0000, // CMIC_MASK_UNICODE | CMIC_MASK_PTINVOKE
                hwnd,
                lpVerb: PCSTR(verb as *const u8),
                lpVerbW: PCWSTR(verb as *const u16),
                nShow: SW_SHOWNORMAL.0,
                ptInvoke: p,
                ..Default::default()
            };
            let _ = menu.InvokeCommand(&info as *const _ as *const CMINVOKECOMMANDINFO);
        }
        DestroyMenu(hmenu)
    }
}
