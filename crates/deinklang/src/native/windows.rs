//! Windows. The program is one for the desktop: Windows opens no console
//! for it, and gives it no output to print to unless the prompt it was
//! started at redirects that.

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use deinklang_effect::win::{self, OnWindows};
use deinklang_engine::identity::NAME;
use deinklang_engine::{Error, InputDevice, Names};
use deinklang_service::attach::Attacher;
use deinklang_service::host::windows::{Lock, Windows};
use deinklang_service::host::{Fault, Host};
use deinklang_text::Texts;
use eframe::egui::IconData;
use eframe::egui_wgpu::WgpuSetupCreateNew;
use eframe::wgpu::Backends;
use eframe::wgpu::rwh::{HasWindowHandle, RawWindowHandle};
use windows::Wdk::System::SystemServices::RtlGetVersion;
use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, InvalidateRect, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
};
use windows::Win32::Storage::FileSystem::{FILE_TYPE_UNKNOWN, GetFileType};
use windows::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::Console::{
    ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_ERROR_HANDLE, STD_HANDLE,
    STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, SetStdHandle,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::RemoteDesktop::{
    NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification, WTSUnRegisterSessionNotification,
};
use windows::Win32::System::SystemInformation::{GetTickCount, OSVERSIONINFOW};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows::Win32::UI::Shell::{
    SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallWindowProcW, DefWindowProcW, GCLP_HICON, GCLP_HICONSM, GUI_INMOVESIZE, GUITHREADINFO,
    GWLP_WNDPROC, GetGUIThreadInfo, GetMessageTime, GetWindowLongPtrW, GetWindowPlacement,
    GetWindowRect, ICON_BIG, ICON_SMALL, IMAGE_ICON, IsIconic, IsWindowVisible, IsZoomed,
    LR_DEFAULTCOLOR, LoadImageW, MB_ICONERROR, MB_OK, MB_SETFOREGROUND, MB_SYSTEMMODAL, MB_TOPMOST,
    MessageBoxW, PostMessageW, PostThreadMessageW, SIZE_MINIMIZED, SM_CXICON, SM_CXSMICON,
    SPI_SETWORKAREA, SW_HIDE, SW_SHOWMAXIMIZED, SW_SHOWMINNOACTIVE, SW_SHOWNA, SW_SHOWNORMAL,
    SWP_NOACTIVATE, SWP_NOZORDER, SendMessageW, SetClassLongPtrW, SetWindowLongPtrW,
    SetWindowPlacement, SetWindowPos, WINDOWPLACEMENT, WM_APP, WM_DESTROY, WM_DPICHANGED,
    WM_MOUSEMOVE, WM_NULL, WM_PAINT, WM_SETICON, WM_SETTINGCHANGE, WM_SIZE, WM_WTSSESSION_CHANGE,
    WNDPROC, WTS_SESSION_LOCK, WTS_SESSION_UNLOCK,
};
use windows::core::{HSTRING, PCWSTR, w};

use super::messages::{self, Way, somebody_is_there, way};
use super::placement::{Edges, Refit, Shown, within};
use super::{Dialog, NotShown, Place, ShowFolder, ShowPlace, graphics, paths};
use crate::logbook;

/// The number of the icon among the resources of the program file, as the
/// build script puts it there.
const ICON: u16 = 1;

/// The handle the program has for `which` of its inputs and outputs, if it
/// leads anywhere.
fn usable(which: STD_HANDLE) -> Option<HANDLE> {
    // SAFETY: Both only look at a handle of this process, and say so if it
    // is none.
    let handle = unsafe { GetStdHandle(which) }.ok()?;
    (unsafe { GetFileType(handle) } != FILE_TYPE_UNKNOWN).then_some(handle)
}

/// Uses the console of the prompt the program was started at, if it was.
/// What the prompt redirects into a file or to another program stays
/// redirected, whatever attaching makes of it.
pub fn console() {
    let outputs = [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE];
    let before = outputs.map(|which| (which, usable(which)));
    // SAFETY: It takes nothing of ours. It fails where there is no console,
    // and where the program is attached to it already.
    if unsafe { AttachConsole(ATTACH_PARENT_PROCESS) }.is_err() {
        return;
    }
    for (which, handle) in before {
        if let Some(handle) = handle {
            // SAFETY: The handle was usable a moment ago, and nothing has
            // closed it. If it is refused, the console's stays.
            let _ = unsafe { SetStdHandle(which, handle) };
        }
    }
}

/// Without anything that takes the error output only a dialog can say that
/// something went wrong. A prompt takes it once [`console`] was called.
pub fn dialog() -> Option<Dialog> {
    usable(STD_ERROR_HANDLE).is_none().then_some(message_box)
}

/// On a thread of its own, for which this one waits. The dialog hands out
/// the messages of its thread, and after a crash the window's may still be
/// waiting for a window that is half gone: that could crash once more.
fn message_box(text: &str) {
    std::thread::scope(|scope| {
        // If there is no thread to be had, the log has to do.
        let _ = std::thread::Builder::new().spawn_scoped(scope, || put_up(text));
    });
}

/// Shows `text` until the user has put it away.
fn put_up(text: &str) {
    let (text, title) = (HSTRING::from(text), HSTRING::from(NAME));
    // Windows may refuse to bring a program to the front that the user is
    // not using, a minimised one for instance. MB_TOPMOST does not help
    // then: the dialog opens behind the window in use. With MB_SYSTEMMODAL
    // it was seen to come on top of that (Windows 11, build 26300). In
    // spite of its name it keeps nobody from using other programs.
    let style = MB_OK | MB_ICONERROR | MB_SETFOREGROUND | MB_TOPMOST | MB_SYSTEMMODAL;
    // SAFETY: Both texts end in a zero and outlive the call.
    unsafe { MessageBoxW(None, &text, &title, style) };
}

pub fn prepare(options: &mut eframe::NativeOptions, texts: Texts, _icon: fn() -> IconData) {
    // The toolkit would scale one picture to the sizes Windows asks for.
    // The program file has one drawn for each: see `opened`. An empty one
    // keeps the toolkit from putting its own in the place.
    options.viewport.icon = Some(Arc::new(IconData::default()));
    let mut setup = WgpuSetupCreateNew::without_display_handle();
    if Backends::from_env().is_none() {
        setup.instance_descriptor.backends = graphics::backends(has_graphics_hardware());
    }
    setup.native_adapter_selector = Some(Arc::new(move |adapters, surface| {
        graphics::choose(adapters, surface, texts)
    }));
    options.wgpu_options.wgpu_setup = setup.into();
}

/// Whether Windows knows a graphics adapter that is not the processor. If
/// it does not say, there may be one.
fn has_graphics_hardware() -> bool {
    // SAFETY: The calls take nothing of ours, and fill a structure that the
    // binding hands over.
    unsafe {
        let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory1>() else {
            return true;
        };
        // The numbers end where there is no further adapter.
        (0..)
            .map_while(|number| factory.EnumAdapters1(number).ok())
            .filter_map(|adapter| adapter.GetDesc1().ok())
            .any(|about| !graphics::is_software(about.VendorId, about.DeviceId, about.Flags))
    }
}

/// What is left to do while the window is there and not yet on the screen.
pub fn opened(context: &eframe::CreationContext<'_>) {
    let Some(window) = window_of(context) else {
        return;
    };
    put_icons(window);
    mind_the_settings(window);
    hear_of_the_lock(window);
    fit(window);
    wake_after_a_crash();
}

fn window_of(context: &eframe::CreationContext<'_>) -> Option<HWND> {
    let handle = context.window_handle().ok()?;
    match handle.as_raw() {
        RawWindowHandle::Win32(handle) => Some(HWND(handle.hwnd.get() as *mut c_void)),
        _ => None,
    }
}

/// The setup next to this program. Windows asks for administrator rights in
/// front of the window.
pub fn attacher(context: &eframe::CreationContext<'_>) -> Option<Box<dyn Attacher>> {
    let owner = window_of(context)?.0 as isize;
    match win::Setup::beside_this_program(owner, logbook::note) {
        Ok(setup) => Some(Box::new(setup)),
        Err(error) => {
            logbook::note(&format!(
                "Windows does not say where this program is: {error}"
            ));
            None
        }
    }
}

/// Gives the window the icon of the program file, in the sizes that its
/// title bar and the taskbar show.
///
/// Its class gets them as well. The taskbar asks the window for its icon
/// when it appears, and does not wait long for the answer; that is when the
/// first frame is drawn, which can take longer. Then it takes the icon of
/// the class, for which it need not ask the window, and stays with that.
fn put_icons(window: HWND) {
    // SAFETY: The window is this thread's own and there.
    let dpi = unsafe { GetDpiForWindow(window) };
    for (kind, of_the_class, metric) in [
        (ICON_BIG, GCLP_HICON, SM_CXICON),
        (ICON_SMALL, GCLP_HICONSM, SM_CXSMICON),
    ] {
        // SAFETY: It only looks a number up.
        let size = unsafe { GetSystemMetricsForDpi(metric, dpi) };
        if let Some(icon) = icon(size) {
            let (kind, icon) = (WPARAM(kind as usize), icon.0 as isize);
            // SAFETY: The icon is never destroyed, so the window and its
            // class can show it for as long as they are there.
            unsafe {
                SendMessageW(window, WM_SETICON, Some(kind), Some(LPARAM(icon)));
                SetClassLongPtrW(window, of_the_class, icon);
            }
        }
    }
}

/// Whether this user's screen is locked, from what the window was told.
static LOCKED: AtomicBool = AtomicBool::new(false);

pub fn locked() -> bool {
    LOCKED.load(Ordering::Relaxed)
}

/// Has Windows tell the window when the user locks the screen, and when they
/// are back. If it is refused, the window goes on as if somebody looked.
fn hear_of_the_lock(window: HWND) {
    // SAFETY: The window is this thread's own and there. That it goes is
    // said to Windows in `minding_settings`.
    if let Err(error) = unsafe { WTSRegisterSessionNotification(window, NOTIFY_FOR_THIS_SESSION) } {
        log::warn!("Windows does not say when the screen is locked: {error}");
    }
}

// All messages of the window arrive on the thread it belongs to.
thread_local! {
    /// What handled the window's messages before [`minding_settings`] did.
    static BEFORE: Cell<WNDPROC> = const { Cell::new(None) };

    /// What changes of the scale have left to be done about the window.
    static REFIT: RefCell<Refit> = const { RefCell::new(Refit::new()) };

    /// Whether the pointer has left the window and not come back yet.
    static LEFT: Cell<bool> = const { Cell::new(false) };

    /// When the window was told last that the screen is locked, in the
    /// milliseconds that messages have as their time.
    static LOCKED_AT: Cell<u32> = const { Cell::new(0) };
}

/// A message of this program to its own window: to see whether there is
/// something to be done about its place. Neither Windows nor the toolkit
/// uses numbers in this range.
const LOOK: u32 = WM_APP + 1;

/// Keeps the window as it is to be when a setting of Windows changes.
///
/// The title bar stays as dark as the window. The toolkit makes it dark
/// with the first frame, but reads the system's colours again whenever any
/// setting changes, the scale of the screen for one, and eframe has no
/// option that keeps it from that.
///
/// And all of the window stays on the screen when the scale changes: the
/// toolkit makes it larger with the scale, however large the screen is. A
/// minimised one it would leave without a size.
fn mind_the_settings(window: HWND) {
    let ours = minding_settings as *const c_void as isize;
    // SAFETY: The window is this thread's own, and both functions are for
    // messages: what Windows names is one, or nothing. Nothing is handled
    // between the two calls: messages arrive on this thread.
    unsafe {
        let before = GetWindowLongPtrW(window, GWLP_WNDPROC);
        BEFORE.set(std::mem::transmute::<isize, WNDPROC>(before));
        SetWindowLongPtrW(window, GWLP_WNDPROC, ours);
    }
}

// They are named without the binding, which is not there on other systems.
const _: () = assert!(
    messages::PAINT == WM_PAINT
        && messages::SETTING_CHANGE == WM_SETTINGCHANGE
        && messages::MOUSE_MOVE == WM_MOUSEMOVE
        && messages::MOUSE_LEAVE == WM_MOUSELEAVE
);

/// Handles the window's messages: as before, but for those that [`way`]
/// tells of. What they say about the scale and the window's size is noted,
/// and acted upon.
unsafe extern "system" fn minding_settings(
    window: HWND,
    message: u32,
    w: WPARAM,
    l: LPARAM,
) -> LRESULT {
    if message == LOOK {
        put_right(window);
        return LRESULT(0);
    }
    if locked() {
        // SAFETY: It only says when the message that is being handled was sent.
        let at = unsafe { GetMessageTime() } as u32;
        if somebody_is_there(message, at, LOCKED_AT.get()) {
            unlocked(window);
        }
    }
    let mut later = false;
    if message == WM_DPICHANGED {
        // Before the toolkit hears of it, which gives the window a size at
        // once. The number is the same for both directions, in two halves.
        let (dpi, shown) = (w.0 as u32 & 0xFFFF, shown(window));
        later = REFIT.with_borrow_mut(|refit| refit.scale(dpi, shown));
    }
    let way = way(message, locked());
    let before = BEFORE.get();
    if message == WM_MOUSELEAVE {
        LEFT.set(true);
    } else if messages::brings_the_pointer(message) && LEFT.take() {
        let beside = LPARAM(messages::beside(l.0));
        // SAFETY: As below.
        unsafe { CallWindowProcW(before, window, WM_MOUSEMOVE, WPARAM(w.0 & 0xFFFF), beside) };
    }
    if way == Way::ToolkitAfterTheMove {
        // SAFETY: It goes to what the window had for this before. A move has
        // its place where that of a button is, and in the lower half of the
        // other number which buttons are held.
        unsafe { CallWindowProcW(before, window, WM_MOUSEMOVE, WPARAM(w.0 & 0xFFFF), l) };
    }
    // SAFETY: The arguments are passed on as they came, to what the window
    // had for this before or to Windows.
    let answer = unsafe {
        match way {
            Way::Windows => DefWindowProcW(window, message, w, l),
            Way::Toolkit | Way::ToolkitAfterTheMove => {
                CallWindowProcW(before, window, message, w, l)
            }
        }
    };
    match message {
        WM_DPICHANGED if later => look_later(window),
        WM_DPICHANGED => put_right(window),
        WM_SETTINGCHANGE if w.0 == SPI_SETWORKAREA.0 as usize => {
            REFIT.with_borrow_mut(Refit::room);
            put_right(window);
        }
        WM_SIZE if w.0 == SIZE_MINIMIZED as usize => {
            if let Some(placement) = placement(window) {
                // SAFETY: It only asks a window that is there.
                let dpi = unsafe { GetDpiForWindow(window) };
                let place = edges(&placement.rcNormalPosition);
                REFIT.with_borrow_mut(|refit| refit.minimised(place, dpi));
            }
        }
        WM_WTSSESSION_CHANGE => match w.0 as u32 {
            WTS_SESSION_LOCK => {
                // SAFETY: It takes nothing and cannot fail.
                LOCKED_AT.set(unsafe { GetTickCount() });
                LOCKED.store(true, Ordering::Relaxed);
            }
            WTS_SESSION_UNLOCK => unlocked(window),
            _ => {}
        },
        WM_DESTROY => {
            // SAFETY: The window is there until this has returned. It says so
            // if nothing was to be told to it, which is no harm.
            let _ = unsafe { WTSUnRegisterSessionNotification(window) };
        }
        // The toolkit can give a size to a window that still is minimised.
        WM_SIZE if shown(window) != Shown::Minimised && REFIT.with_borrow_mut(Refit::back) => {
            look_later(window);
        }
        _ => {}
    }
    answer
}

/// The user is back. The window is drawn at once: nothing was behind the
/// lock, and its next look after itself can be more than a second away.
fn unlocked(window: HWND) {
    LOCKED.store(false, Ordering::Relaxed);
    // SAFETY: The window is there. If it is not to be had, that next look
    // does it.
    let _ = unsafe { InvalidateRect(Some(window), None, false) };
}

/// Has the window looked after once what is going on with it is over.
fn look_later(window: HWND) {
    // SAFETY: A message without anything in it, to a window of this thread.
    // If the queue is full, the next change of its size does it.
    let _ = unsafe { PostMessageW(Some(window), LOOK, WPARAM(0), LPARAM(0)) };
}

/// Does what is to be done about the window's place, if anything is.
fn put_right(window: HWND) {
    let shown = shown(window);
    // Not borrowed any more when the window hears of what is done to it.
    let due = REFIT.with_borrow_mut(|refit| refit.take(shown));
    if let Some(place) = due.place {
        give_place(window, place);
    }
    if due.fit {
        fit(window);
    }
}

/// How the window is shown right now.
fn shown(window: HWND) -> Shown {
    let mut about = GUITHREADINFO {
        cbSize: size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: The window is there, and the last call fills a structure of
    // ours that says how long it is.
    unsafe {
        if IsIconic(window).as_bool() {
            Shown::Minimised
        } else if IsZoomed(window).as_bool() {
            Shown::Maximised
        } else if GetGUIThreadInfo(GetCurrentThreadId(), &mut about).is_ok()
            && about.flags.contains(GUI_INMOVESIZE)
        {
            Shown::Moving
        } else {
            Shown::Open
        }
    }
}

/// How the window is shown, and the place it has in its own size. That is
/// counted from the corner of what the taskbar leaves, not of the screen,
/// so it is only good for giving it back.
fn placement(window: HWND) -> Option<WINDOWPLACEMENT> {
    let mut placement = WINDOWPLACEMENT {
        length: size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    // SAFETY: The window is there, and the call fills a structure of ours
    // that says how long it is.
    unsafe { GetWindowPlacement(window, &mut placement) }.ok()?;
    Some(placement)
}

/// Gives the window the place it is to have in its own size, and leaves it
/// minimised, maximised or hidden if it is.
fn give_place(window: HWND, place: Edges) {
    let Some(mut placement) = placement(window) else {
        return;
    };
    // SAFETY: It only asks a window that is there.
    let visible = unsafe { IsWindowVisible(window) }.as_bool();
    // None of them takes the keyboard from the program in use, except the
    // one for a maximised window, for which there is no other.
    let command = match shown(window) {
        _ if !visible => SW_HIDE,
        Shown::Minimised => SW_SHOWMINNOACTIVE,
        Shown::Maximised => SW_SHOWMAXIMIZED,
        Shown::Open | Shown::Moving => SW_SHOWNA,
    };
    placement.showCmd = command.0 as u32;
    placement.rcNormalPosition = RECT {
        left: place.left,
        top: place.top,
        right: place.right,
        bottom: place.bottom,
    };
    // SAFETY: The window is there, and the structure is what the last call
    // filled, with another place. If it is refused, the window stays as the
    // toolkit made it.
    let _ = unsafe { SetWindowPlacement(window, &placement) };
}

/// Moves the window to where all of it is on the screen and none behind the
/// taskbar, and makes it smaller if it has to be.
fn fit(window: HWND) {
    let mut about = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let mut frame = RECT::default();
    // SAFETY: The window is there, and the calls fill structures of ours, of
    // which the first says how long it is.
    unsafe {
        let screen = MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST);
        if !GetMonitorInfoW(screen, &mut about).as_bool()
            || GetWindowRect(window, &mut frame).is_err()
        {
            return;
        }
        let place = within(edges(&frame), edges(&about.rcWork));
        if place != edges(&frame) {
            let (width, height) = (place.right - place.left, place.bottom - place.top);
            let flags = SWP_NOZORDER | SWP_NOACTIVATE;
            // If it is refused, the window stays as the toolkit made it.
            let _ = SetWindowPos(window, None, place.left, place.top, width, height, flags);
        }
    }
}

fn edges(area: &RECT) -> Edges {
    Edges {
        left: area.left,
        top: area.top,
        right: area.right,
        bottom: area.bottom,
    }
}

/// Has a crash of this thread, the window's, come to its end at once. The
/// toolkit catches it and goes on with it after the next message to the
/// thread; a minimised window may get none for as long as it is, and all
/// that while the thread would run in circles and the user hear nothing.
fn wake_after_a_crash() {
    // SAFETY: It takes nothing and cannot fail.
    let thread = unsafe { GetCurrentThreadId() };
    let usual = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |crash| {
        usual(crash);
        // SAFETY: A message that means nothing and carries nothing. If the
        // thread is gone there is nobody to wake.
        let _ = unsafe { PostThreadMessageW(thread, WM_NULL, WPARAM(0), LPARAM(0)) };
    }));
}

/// The icon of the program file, `size` pixels wide.
fn icon(size: i32) -> Option<HANDLE> {
    // A number in the place of a name is how a resource is asked for by
    // its number.
    let name = PCWSTR(usize::from(ICON) as *const u16);
    // SAFETY: The module is the program itself, which stays loaded, and the
    // name is a number.
    unsafe {
        let program = GetModuleHandleW(None).ok()?;
        LoadImageW(
            Some(program.into()),
            name,
            IMAGE_ICON,
            size,
            size,
            LR_DEFAULTCOLOR,
        )
        .ok()
    }
}

pub fn plain(path: PathBuf) -> PathBuf {
    paths::plain(path)
}

pub fn folders() -> Option<ShowFolder> {
    Some(show_folder)
}

fn show_folder(folder: &Path, not_shown: NotShown) {
    show("The log folder", Order::explore(folder), not_shown);
}

pub fn guide() -> Option<ShowPlace> {
    Some(show_place)
}

/// The names of the two pages are those Microsoft documents (Learn, "Launch
/// Windows Settings").
fn show_place(place: &Place, not_shown: NotShown) {
    let (what, order) = match place {
        Place::SetupFolder(folder) => ("The setup folder", Order::explore(folder)),
        Place::SoundSettings => (
            "The page ms-settings:sound",
            Order::open("ms-settings:sound"),
        ),
        Place::PrivacySettings => (
            "The page ms-settings:privacy-microphone",
            Order::open("ms-settings:privacy-microphone"),
        ),
    };
    show(what, order, not_shown);
}

/// What Windows is to do with something.
struct Order {
    verb: PCWSTR,
    what: HSTRING,
}

// SAFETY: The verb is one of the constants below, which are there for as long
// as the program is.
unsafe impl Send for Order {}

impl Order {
    /// Something only folders can do. With "open", Windows could take the name
    /// for that of a program next to the folder.
    fn explore(folder: &Path) -> Self {
        Self {
            verb: w!("explore"),
            what: HSTRING::from(folder),
        }
    }

    /// For an address that this program knows, and nobody else has a say in.
    fn open(address: &'static str) -> Self {
        Self {
            verb: w!("open"),
            what: HSTRING::from(address),
        }
    }
}

/// On a thread of its own: Windows may take its time, load what other
/// programs have added to its file manager and hand out messages
/// meanwhile, and the window is in the middle of a frame.
fn show(what: &'static str, order: Order, not_shown: NotShown) {
    let failed = move |error: &dyn std::fmt::Display| {
        logbook::note(&format!("{what} was not shown: {error}"));
        not_shown();
    };
    let there = failed.clone();
    // Dropped, the thread goes on by itself.
    let started = std::thread::Builder::new().spawn(move || {
        if let Err(error) = carry_out(&order) {
            there(&error);
        }
    });
    if let Err(error) = started {
        failed(&error);
    }
}

/// Has Windows carry out `order`, and returns once it has been told.
fn carry_out(order: &Order) -> windows::core::Result<()> {
    // What the file manager is made of may ask for this.
    // SAFETY: The thread is ours, and nothing on it has asked for another
    // kind before. It is given back below if it was granted.
    let ready = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
    let mut execute = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        // The thread ends right after the call and hands out no messages,
        // so nothing may be left to be done behind its back. And what goes
        // wrong is said by the window and the log: a box of Windows' own
        // would come up beside the window, from a thread that knows
        // nothing of it.
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpVerb: order.verb,
        lpFile: PCWSTR(order.what.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // SAFETY: The structure says how long it is, and both texts in it end in
    // a zero and outlive the call.
    let told = unsafe { ShellExecuteExW(&mut execute) };
    if ready.is_ok() {
        // SAFETY: The counterpart of the call above, on the same thread.
        unsafe { CoUninitialize() };
    }
    told
}

/// Windows and its build. The first number is 10 on Windows 11 as well:
/// that begins with build 22000.
pub fn version() -> String {
    let mut version = OSVERSIONINFOW {
        dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32,
        ..Default::default()
    };
    // SAFETY: The structure says how long it is, and the call only fills it.
    let _ = unsafe { RtlGetVersion(&mut version) };
    format!(
        "Windows {}.{}.{}",
        version.dwMajorVersion, version.dwMinorVersion, version.dwBuildNumber
    )
}

/// The audio side, which holds the lock of a service for as long as it is
/// there, and has begun to look at the machine.
///
/// A service of the program's own takes that lock itself
/// ([`Host::claim`]). Once there is one here it must not ask for this as
/// well: it would find the lock taken, by itself.
pub fn claim() -> Result<OnWindows<Lock>, Fault> {
    let lock = Windows::for_this_user()?.claim()?;
    win::effect(Some(lock)).map_err(|error| Fault::System {
        // It is about no file.
        path: PathBuf::new(),
        words: error.to_string(),
    })
}

/// Other programs go on seeing the real microphone under its own name.
pub fn audio(_names: Names, claimed: OnWindows<Lock>) -> OnWindows<Lock> {
    claimed
}

pub fn inputs() -> Result<Vec<InputDevice>, Error> {
    win::inputs().map_err(Error::Backend)
}

pub const SET_UP_ELSEWHERE: bool = true;

#[cfg(test)]
mod tests {
    use std::sync::{Mutex, MutexGuard, PoisonError};

    use windows::Win32::Globalization::GetACP;
    use windows::Win32::Graphics::Gdi::{GetUpdateRect, UpdateWindow, ValidateRect};
    use windows::Win32::UI::HiDpi::{
        AreDpiAwarenessContextsEqual, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        GetThreadDpiAwarenessContext,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, DispatchMessageW, GWL_STYLE, GetClassLongPtrW, MSG,
        PM_REMOVE, PeekMessageW, SPI_GETWORKAREA, SW_SHOWNOACTIVATE, ShowWindow,
        SystemParametersInfoW, WINDOW_EX_STYLE, WM_GETTEXTLENGTH, WM_LBUTTONDOWN, WM_LBUTTONUP,
        WM_XBUTTONUP, WS_MAXIMIZE, WS_OVERLAPPEDWINDOW, WTS_CONSOLE_CONNECT,
    };
    use windows::core::w;

    use super::*;

    #[test]
    fn the_program_file_has_an_icon_in_every_size_windows_asks_for() {
        for size in [16, 20, 24, 32, 40, 48, 64, 96, 256] {
            assert!(icon(size).is_some(), "{size}");
        }
    }

    #[test]
    fn a_folder_that_is_gone_is_not_taken_for_shown() {
        let name = format!("deinklang-no-such-folder-{}", std::process::id());
        let order = Order::explore(&std::env::temp_dir().join(name));
        let answer = std::thread::spawn(move || carry_out(&order));
        assert!(answer.join().unwrap().is_err());
    }

    #[test]
    fn whoever_asked_for_a_folder_that_is_gone_is_told() {
        let name = format!("deinklang-no-such-folder-{}", std::process::id());
        let (tell, told) = std::sync::mpsc::channel();
        let not_shown = Arc::new(move || tell.send(()).unwrap());
        let folder = std::env::temp_dir().join(name);
        show_folder(&folder, not_shown.clone());
        show_place(&Place::SetupFolder(folder), not_shown);
        let patience = std::time::Duration::from_secs(60);
        for _ in 0..2 {
            assert_eq!(told.recv_timeout(patience), Ok(()));
        }
    }

    /// A window that is never shown, `width` and `height` pixels large, of a
    /// class that every program has.
    fn hidden_window(width: i32, height: i32) -> HWND {
        // SAFETY: The texts are constants, and the class is Windows' own.
        unsafe {
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("STATIC"),
                w!("a title"),
                WS_OVERLAPPEDWINDOW,
                0,
                0,
                width,
                height,
                None,
                None,
                None,
                None,
            )
        }
        .unwrap()
    }

    #[test]
    fn a_window_and_its_class_get_the_icon_and_the_window_goes_on_as_before() {
        let window = hidden_window(200, 100);
        put_icons(window);
        mind_the_settings(window);
        // SAFETY: The window is this thread's own and there until the end.
        unsafe {
            for of_the_class in [GCLP_HICON, GCLP_HICONSM] {
                assert_ne!(GetClassLongPtrW(window, of_the_class), 0);
            }
            // What is no news of a setting is still handled by the class.
            let length = SendMessageW(window, WM_GETTEXTLENGTH, None, None);
            assert_eq!(length.0, 7);
            SendMessageW(window, WM_SETTINGCHANGE, None, None);
            DestroyWindow(window).unwrap();
        }
    }

    thread_local! {
        /// The messages the toolkit would have got from [`toolkit`]'s window.
        static GOT: RefCell<Vec<(u32, usize, isize)>> = const { RefCell::new(Vec::new()) };
    }

    /// Whether the screen is locked is one for all threads, and a button that
    /// is pressed ends it: tests of the two are not to run at once.
    fn alone() -> MutexGuard<'static, ()> {
        static ONE: Mutex<()> = Mutex::new(());
        ONE.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Stands for the toolkit: notes what it gets, and leaves it to Windows.
    unsafe extern "system" fn toolkit(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        GOT.with_borrow_mut(|got| got.push((message, w.0, l.0)));
        // SAFETY: Passed on as it came.
        unsafe { DefWindowProcW(window, message, w, l) }
    }

    /// Has [`toolkit`] handle what the window does not handle itself.
    fn listen_in(window: HWND) {
        // SAFETY: The window is this thread's own, and the function is one
        // for messages.
        unsafe { SetWindowLongPtrW(window, GWLP_WNDPROC, toolkit as *const c_void as isize) };
        mind_the_settings(window);
    }

    #[test]
    fn a_button_is_pressed_and_let_go_where_windows_says_it_was() {
        let _alone = alone();
        let window = hidden_window(200, 100);
        listen_in(window);
        GOT.take();
        // The place is in the two halves of the last number.
        let (begun, ended) = (30 | 40 << 16, 30 | 6 << 16);
        let messages = [
            (WM_LBUTTONDOWN, 0x0001, begun),
            (WM_LBUTTONUP, 0, ended),
            // Which of the two extra buttons it is, no move says.
            (WM_XBUTTONUP, 0x0002_0001, ended),
        ];
        for (message, w, l) in messages {
            // SAFETY: The window is this thread's own and there.
            unsafe { SendMessageW(window, message, Some(WPARAM(w)), Some(LPARAM(l))) };
        }
        let expected =
            messages.map(|(message, w, l)| [(WM_MOUSEMOVE, w & 0xFFFF, l), (message, w, l)]);
        let mut got = GOT.take();
        // Windows makes further messages of some of them.
        let of_the_mouse = WM_MOUSEMOVE..=WM_XBUTTONUP;
        got.retain(|(message, ..)| of_the_mouse.contains(message));
        assert_eq!(got, expected.concat());
        // SAFETY: As above.
        unsafe { DestroyWindow(window) }.unwrap();
    }

    #[test]
    fn a_pointer_that_comes_back_to_where_it_left_the_window_has_moved_there() {
        let _alone = alone();
        let window = hidden_window(200, 100);
        listen_in(window);
        GOT.take();
        let place = 30 | 40 << 16;
        let beside = 31 | 40 << 16;
        let send = |message, w, l| {
            // SAFETY: The window is this thread's own and there.
            unsafe { SendMessageW(window, message, Some(WPARAM(w)), Some(LPARAM(l))) };
        };
        let got = || {
            let mut got = GOT.take();
            got.retain(|(message, ..)| (WM_MOUSEMOVE..=WM_LBUTTONUP).contains(message));
            got
        };
        let moved = |place| (WM_MOUSEMOVE, 0, place);
        // Nothing is added while it stays, and nothing when it leaves: the
        // toolkit would take that for its return, and Windows say at once that
        // it has left, without end.
        send(WM_MOUSEMOVE, 0, place);
        assert_eq!(got(), [moved(place)]);
        send(WM_MOUSELEAVE, 0, 0);
        assert_eq!(got(), []);
        send(WM_MOUSEMOVE, 0, place);
        assert_eq!(got(), [moved(beside), moved(place)]);
        send(WM_MOUSEMOVE, 0, place);
        assert_eq!(got(), [moved(place)]);
        // Also if the first thing that is heard of it is a click.
        send(WM_MOUSELEAVE, 0, 0);
        send(WM_LBUTTONDOWN, 1, place);
        let held = |place| (WM_MOUSEMOVE, 1, place);
        let pressed = (WM_LBUTTONDOWN, 1, place);
        assert_eq!(got(), [held(beside), held(place), pressed]);
        // SAFETY: As above.
        unsafe { DestroyWindow(window) }.unwrap();
    }

    #[test]
    fn the_window_hears_that_the_screen_is_locked_and_that_the_user_is_back() {
        let _alone = alone();
        let window = hidden_window(200, 100);
        listen_in(window);
        hear_of_the_lock(window);
        assert!(!locked());
        // One that is not shown is never to be drawn.
        // SAFETY: The window is this thread's own and there.
        let _ = unsafe { ShowWindow(window, SW_SHOWNOACTIVATE) };
        // SAFETY: As above.
        let to_be_drawn = || unsafe { GetUpdateRect(window, None, false) }.as_bool();
        // SAFETY: As above.
        unsafe { ValidateRect(Some(window), None) }.unwrap();
        let tell = |what: u32| {
            // SAFETY: The window is this thread's own and there.
            unsafe {
                let what = Some(WPARAM(what as usize));
                SendMessageW(window, WM_WTSSESSION_CHANGE, what, None);
            }
        };
        tell(WTS_SESSION_LOCK);
        assert!(locked());
        // Anything else that happens to the session changes nothing.
        tell(WTS_CONSOLE_CONNECT);
        assert!(locked());
        assert!(!to_be_drawn());
        // Whether the toolkit is asked to draw the window, which then counts
        // as drawn either way: Windows would ask without end otherwise.
        let draws = || {
            GOT.take();
            // SAFETY: As above.
            unsafe {
                let _ = InvalidateRect(Some(window), None, false);
                let _ = UpdateWindow(window);
            }
            assert!(!to_be_drawn());
            GOT.take().iter().any(|(message, ..)| *message == WM_PAINT)
        };
        assert!(!draws(), "nobody sees it");
        tell(WTS_SESSION_UNLOCK);
        assert!(!locked());
        assert!(to_be_drawn(), "at once");
        assert!(draws());
        // If the news of that does not come, a click will do, but not one that
        // has waited since before the lock. Only a message that waits has a time
        // of its own, in steps of some 16 milliseconds.
        let press = || {
            // SAFETY: As above.
            unsafe { PostMessageW(Some(window), WM_LBUTTONDOWN, WPARAM(0), LPARAM(0)) }.unwrap();
        };
        let hand_out = || {
            let mut message = MSG::default();
            let (first, last) = (WM_LBUTTONDOWN, WM_LBUTTONDOWN);
            // SAFETY: As above, and the message is a structure of ours.
            unsafe {
                assert!(PeekMessageW(&mut message, Some(window), first, last, PM_REMOVE).as_bool());
                DispatchMessageW(&message);
            }
        };
        press();
        std::thread::sleep(std::time::Duration::from_millis(50));
        tell(WTS_SESSION_LOCK);
        hand_out();
        assert!(locked() && !draws());
        press();
        hand_out();
        assert!(!locked());
        assert!(to_be_drawn() && draws());
        // SAFETY: As above.
        unsafe { DestroyWindow(window) }.unwrap();
    }

    /// Where the window is.
    fn place(window: HWND) -> Edges {
        let mut frame = RECT::default();
        // SAFETY: The call fills a structure of ours.
        unsafe { GetWindowRect(window, &mut frame) }.unwrap();
        edges(&frame)
    }

    /// What the taskbar leaves of the main screen.
    fn room() -> Edges {
        let mut room = RECT::default();
        let place = Some((&raw mut room).cast());
        // SAFETY: The call fills a structure of ours.
        unsafe { SystemParametersInfoW(SPI_GETWORKAREA, 0, place, Default::default()) }.unwrap();
        edges(&room)
    }

    #[test]
    fn a_window_that_is_too_large_is_fitted_into_what_the_taskbar_leaves() {
        let window = hidden_window(20_000, 20_000);
        fit(window);
        assert_eq!(place(window), room());
        // SAFETY: The window is this thread's own.
        unsafe { DestroyWindow(window) }.unwrap();
    }

    #[test]
    fn a_window_that_has_grown_with_the_scale_is_fitted_again_unless_it_is_maximised() {
        let window = hidden_window(20_000, 20_000);
        mind_the_settings(window);
        let large = place(window);
        assert_ne!(large, room());
        let suggested = RECT {
            left: large.left,
            top: large.top,
            right: large.right,
            bottom: large.bottom,
        };
        // Twice 96 dots an inch, in both directions.
        let scale = WPARAM(192 | 192 << 16);
        // SAFETY: The window is this thread's own and there until the end,
        // and the message comes with the area it is to come with.
        unsafe {
            let area = LPARAM((&raw const suggested) as isize);
            let style = GetWindowLongPtrW(window, GWL_STYLE);
            SetWindowLongPtrW(window, GWL_STYLE, style | WS_MAXIMIZE.0 as isize);
            SendMessageW(window, WM_DPICHANGED, Some(scale), Some(area));
            assert_eq!(place(window), large);
            SetWindowLongPtrW(window, GWL_STYLE, style);
            SendMessageW(window, WM_DPICHANGED, Some(scale), Some(area));
        }
        assert_eq!(place(window), room());
        // SAFETY: As above.
        unsafe { DestroyWindow(window) }.unwrap();
    }

    /// Hands out the messages that are waiting for this thread's windows.
    fn hand_out() {
        let mut message = MSG::default();
        // SAFETY: The calls fill a structure of ours and pass it on.
        unsafe {
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&message);
            }
        }
    }

    #[test]
    fn a_window_that_was_minimised_when_the_scale_changed_comes_back_with_its_size() {
        let window = hidden_window(400, 300);
        mind_the_settings(window);
        // SAFETY: The window is this thread's own and there until the end,
        // and the message comes with the area it is to come with.
        unsafe {
            let _ = ShowWindow(window, SW_SHOWMINNOACTIVE);
            assert!(IsIconic(window).as_bool());
            // As small as the toolkit makes it.
            let thin = RECT {
                right: 22,
                bottom: 56,
                ..Default::default()
            };
            let twice = 2 * GetDpiForWindow(window) as usize;
            let scale = WPARAM(twice | twice << 16);
            let area = LPARAM((&raw const thin) as isize);
            SendMessageW(window, WM_DPICHANGED, Some(scale), Some(area));
            hand_out();
            assert!(IsIconic(window).as_bool(), "it stays minimised");
            let _ = ShowWindow(window, SW_SHOWNOACTIVATE);
        }
        hand_out();
        let twice_as_large = Edges {
            left: 0,
            top: 0,
            right: 800,
            bottom: 600,
        };
        assert_eq!(place(window), within(twice_as_large, room()));
        // SAFETY: The window is this thread's own.
        unsafe { DestroyWindow(window) }.unwrap();
    }

    #[test]
    fn windows_goes_by_the_manifest() {
        // SAFETY: Both only ask how this process runs.
        let (code_page, sharp) = unsafe {
            let context = GetThreadDpiAwarenessContext();
            let wanted = DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2;
            (GetACP(), AreDpiAwarenessContextsEqual(context, wanted))
        };
        assert_eq!(code_page, 65_001);
        assert!(sharp.as_bool());
    }

    #[test]
    fn a_program_whose_error_output_is_read_shows_no_dialog() {
        // Tests are run by a program that reads what they say, or at a
        // prompt.
        assert!(dialog().is_none());
        assert!(usable(STD_ERROR_HANDLE).is_some());
        let version = version();
        assert!(version.starts_with("Windows 10.0."), "{version}");
    }
}
