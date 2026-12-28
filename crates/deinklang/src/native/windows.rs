//! Windows. The program is one for the desktop: Windows opens no console
//! for it, and gives it no output to print to unless the prompt it was
//! started at redirects that.

use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::Arc;

use deinklang_engine::identity::NAME;
use deinklang_text::Texts;
use eframe::egui::IconData;
use eframe::egui_wgpu::WgpuSetupCreateNew;
use eframe::wgpu::Backends;
use eframe::wgpu::rwh::{HasWindowHandle, RawWindowHandle};
use windows::Wdk::System::SystemServices::RtlGetVersion;
use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, WPARAM};
use windows::Win32::Storage::FileSystem::{FILE_TYPE_UNKNOWN, GetFileType};
use windows::Win32::System::Console::{
    ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_ERROR_HANDLE, STD_HANDLE,
    STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, SetStdHandle,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::SystemInformation::OSVERSIONINFOW;
use windows::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows::Win32::UI::WindowsAndMessaging::{
    ICON_BIG, ICON_SMALL, IMAGE_ICON, LR_DEFAULTCOLOR, LoadImageW, MB_ICONERROR, MB_OK,
    MB_SETFOREGROUND, MessageBoxW, SM_CXICON, SM_CXSMICON, SendMessageW, WM_SETICON,
};
use windows::core::{HSTRING, PCWSTR};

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
    let style = MB_OK | MB_ICONERROR | MB_SETFOREGROUND;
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
        setup.instance_descriptor.backends = graphics::BACKENDS;
    }
    setup.native_adapter_selector = Some(Arc::new(move |adapters, surface| {
        graphics::choose(adapters, surface, texts)
    }));
    options.wgpu_options.wgpu_setup = setup.into();
}

/// Gives the window the icon of the program file, in the sizes that its
/// title bar and the taskbar show.
pub fn opened(context: &eframe::CreationContext<'_>) {
    let Ok(handle) = context.window_handle() else {
        return;
    };
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
        return;
    };
    let window = HWND(handle.hwnd.get() as *mut c_void);
    // SAFETY: The window is this thread's own and stays while `context` is
    // borrowed.
    let dpi = unsafe { GetDpiForWindow(window) };
    for (kind, metric) in [(ICON_BIG, SM_CXICON), (ICON_SMALL, SM_CXSMICON)] {
        // SAFETY: It only looks a number up.
        let size = unsafe { GetSystemMetricsForDpi(metric, dpi) };
        if let Some(icon) = icon(size) {
            let (kind, icon) = (WPARAM(kind as usize), LPARAM(icon.0 as isize));
            // SAFETY: The icon is never destroyed, so the window can show
            // it for as long as it is there.
            unsafe { SendMessageW(window, WM_SETICON, Some(kind), Some(icon)) };
        }
    }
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

    use super::*;

    #[test]
    fn the_program_file_has_an_icon_in_every_size_windows_asks_for() {
        for size in [16, 20, 24, 32, 40, 48, 64, 96, 256] {
            assert!(icon(size).is_some(), "{size}");
        }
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
