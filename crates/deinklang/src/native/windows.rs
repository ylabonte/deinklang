//! Windows. The program is one for the desktop: Windows opens no console
//! for it, and gives it no output to print to unless the prompt it was
//! started at redirects that.

use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicIsize, Ordering};

use deinklang_engine::identity::NAME;
use deinklang_text::Texts;
use eframe::egui::IconData;
use eframe::egui_wgpu::WgpuSetupCreateNew;
use eframe::wgpu::Backends;
use eframe::wgpu::rwh::{HasWindowHandle, RawWindowHandle};
use windows::Wdk::System::SystemServices::RtlGetVersion;
use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
};
use windows::Win32::Storage::FileSystem::{FILE_TYPE_UNKNOWN, GetFileType};
use windows::Win32::System::Console::{
    ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_ERROR_HANDLE, STD_HANDLE,
    STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, SetStdHandle,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemInformation::OSVERSIONINFOW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows::Win32::UI::WindowsAndMessaging::{
    CallWindowProcW, DefWindowProcW, GCLP_HICON, GCLP_HICONSM, GUI_INMOVESIZE, GUITHREADINFO,
    GWLP_WNDPROC, GetGUIThreadInfo, GetWindowLongPtrW, GetWindowRect, ICON_BIG, ICON_SMALL,
    IMAGE_ICON, IsIconic, IsZoomed, LR_DEFAULTCOLOR, LoadImageW, MB_ICONERROR, MB_OK,
    MB_SETFOREGROUND, MB_SYSTEMMODAL, MB_TOPMOST, MessageBoxW, PostThreadMessageW, SM_CXICON,
    SM_CXSMICON, SPI_SETWORKAREA, SWP_NOACTIVATE, SWP_NOZORDER, SendMessageW, SetClassLongPtrW,
    SetWindowLongPtrW, SetWindowPos, WM_DPICHANGED, WM_NULL, WM_SETICON, WM_SETTINGCHANGE, WNDPROC,
};
use windows::core::{HSTRING, PCWSTR};

use super::placement::{Edges, News, Refit, within};
use super::{Dialog, graphics, paths};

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
    let Ok(handle) = context.window_handle() else {
        return;
    };
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
        return;
    };
    let window = HWND(handle.hwnd.get() as *mut c_void);
    put_icons(window);
    mind_the_settings(window);
    fit(window);
    wake_after_a_crash();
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

/// What handled the window's messages before [`minding_settings`] did.
static BEFORE: AtomicIsize = AtomicIsize::new(0);

/// Whether the window is to be fitted into the screen once more.
static REFIT: Refit = Refit::new();

/// Keeps the window as it is to be when a setting of Windows changes.
///
/// The title bar stays as dark as the window. The toolkit makes it dark
/// with the first frame, but reads the system's colours again whenever any
/// setting changes, the scale of the screen for one, and eframe has no
/// option that keeps it from that.
///
/// And all of the window stays on the screen when the scale changes: the
/// toolkit makes it larger with the scale, however large the screen is.
fn mind_the_settings(window: HWND) {
    let ours = minding_settings as *const c_void as isize;
    // SAFETY: The window is this thread's own, and the function is one for
    // messages. Nothing is handled between the two calls: messages arrive
    // on this thread.
    unsafe {
        BEFORE.store(GetWindowLongPtrW(window, GWLP_WNDPROC), Ordering::Relaxed);
        SetWindowLongPtrW(window, GWLP_WNDPROC, ours);
    }
}

/// Handles the window's messages: the news of a changed setting the way
/// Windows does for any window, and all others as before. After a change
/// of the scale the window is fitted again.
unsafe extern "system" fn minding_settings(
    window: HWND,
    message: u32,
    w: WPARAM,
    l: LPARAM,
) -> LRESULT {
    // SAFETY: The arguments are passed on as they came, to what the window
    // had for this before.
    let answer = unsafe {
        if message == WM_SETTINGCHANGE {
            DefWindowProcW(window, message, w, l)
        } else {
            let before = std::mem::transmute::<isize, WNDPROC>(BEFORE.load(Ordering::Relaxed));
            CallWindowProcW(before, window, message, w, l)
        }
    };
    let news = match message {
        WM_DPICHANGED => News::Scale,
        WM_SETTINGCHANGE if w.0 == SPI_SETWORKAREA.0 as usize => News::Room,
        _ => return answer,
    };
    if REFIT.is_due(news, is_placed_by_others(window)) {
        fit(window);
    }
    answer
}

/// Whether it is not for this program to say where the window is: it is
/// maximised or minimised, or the user is moving it, perhaps to another
/// screen.
fn is_placed_by_others(window: HWND) -> bool {
    let mut about = GUITHREADINFO {
        cbSize: size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: The window is there, and the last call fills a structure of
    // ours that says how long it is.
    unsafe {
        IsZoomed(window).as_bool()
            || IsIconic(window).as_bool()
            || GetGUIThreadInfo(GetCurrentThreadId(), &mut about).is_ok()
                && about.flags.contains(GUI_INMOVESIZE)
    }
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

#[cfg(test)]
mod tests {
    use windows::Win32::Globalization::GetACP;
    use windows::Win32::UI::HiDpi::{
        AreDpiAwarenessContextsEqual, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        GetThreadDpiAwarenessContext,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, GWL_STYLE, GetClassLongPtrW, SPI_GETWORKAREA,
        SystemParametersInfoW, WINDOW_EX_STYLE, WM_GETTEXTLENGTH, WS_MAXIMIZE, WS_OVERLAPPEDWINDOW,
    };
    use windows::core::w;

    use super::*;

    #[test]
    fn the_program_file_has_an_icon_in_every_size_windows_asks_for() {
        for size in [16, 20, 24, 32, 40, 48, 64, 96, 256] {
            assert!(icon(size).is_some(), "{size}");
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
