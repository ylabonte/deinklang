//! Which graphics adapter draws the window on Windows, and through what.
//!
//! Direct3D 12 comes first: it is the one every driver there is made for,
//! and Windows brings an adapter for it that needs no hardware. OpenGL is
//! for hardware too old for that. Vulkan is not asked for: loading it
//! brings along whatever overlays and recorders have hooked into it.
//! `WGPU_BACKEND` overrules the choice.

use deinklang_text::{Message, Texts};
use eframe::wgpu::{Adapter, AdapterInfo, Backend, Backends, Surface};

use super::is_the_processor;

/// What is looked at, if the user does not say otherwise. OpenGL only where
/// there is `hardware`: without any there is nothing it could be needed
/// for, and all Windows then has of it is a version from 1997, which costs
/// a moment to find and a warning in the log to turn down.
pub fn backends(hardware: bool) -> Backends {
    if hardware {
        Backends::DX12 | Backends::GL
    } else {
        Backends::DX12
    }
}

/// What Windows' own adapter that draws on the processor is known by: the
/// numbers of its vendor, Microsoft, and of the device.
const BASIC_RENDER_DRIVER: (u32, u32) = (0x1414, 0x8c);

/// `DXGI_ADAPTER_FLAG_SOFTWARE`, which the binding has on Windows only.
const SOFTWARE: u32 = 2;

/// Whether an adapter that DXGI describes like this is the processor. Where
/// that also has to feed the screen Windows lists it twice, and only one of
/// the two says that it is software.
pub fn is_software(vendor: u32, device: u32, flags: u32) -> bool {
    flags & SOFTWARE != 0 || (vendor, device) == BASIC_RENDER_DRIVER
}

/// How far back an adapter stands: any hardware goes before drawing on the
/// processor, then Direct3D before anything else.
fn rank(adapter: &AdapterInfo) -> (bool, bool) {
    (is_the_processor(adapter), adapter.backend != Backend::Dx12)
}

/// The adapter for the window that shows `surface`. Of several that stand
/// equal it is the first Windows names, which is the one the main screen
/// is connected to: a window as plain as this gains nothing from waking a
/// second, faster one.
pub fn choose(
    adapters: &[Adapter],
    surface: Option<&Surface<'_>>,
    texts: Texts,
) -> Result<Adapter, String> {
    let shows = |adapter: &Adapter| surface.is_none_or(|it| adapter.is_surface_supported(it));
    foremost(adapters, shows, Adapter::get_info)
        .cloned()
        .ok_or_else(|| texts.say(Message::NoGraphics))
}

/// The first of those that can show the window and stand foremost.
fn foremost<A>(
    adapters: &[A],
    shows: impl Fn(&A) -> bool,
    info: impl Fn(&A) -> AdapterInfo,
) -> Option<&A> {
    adapters
        .iter()
        .filter(|adapter| shows(adapter))
        .min_by_key(|adapter| rank(&info(adapter)))
}

#[cfg(test)]
pub mod tests {
    use deinklang_text::{Language, proof};
    use eframe::wgpu::DeviceType;

    use super::*;

    pub fn adapter(name: &str, backend: Backend, device_type: DeviceType) -> AdapterInfo {
        AdapterInfo {
            name: name.into(),
            ..AdapterInfo::new(device_type, backend)
        }
    }

    #[test]
    fn hardware_goes_before_the_processor_and_direct3d_before_opengl() {
        use {Backend::Dx12, Backend::Gl};
        let warp = "Microsoft Basic Render Driver";
        let mapped = "D3D12 (Microsoft Basic Render Driver)";
        // In the order they are wanted in.
        let wanted = [
            adapter("GeForce", Dx12, DeviceType::DiscreteGpu),
            adapter("GeForce/PCIe/SSE2", Gl, DeviceType::Other),
            adapter(warp, Dx12, DeviceType::Cpu),
            adapter(mapped, Gl, DeviceType::Other),
        ];
        assert!(wanted.is_sorted_by(|a, b| rank(a) < rank(b)));
        // Which hardware it is makes no difference: Windows' order decides.
        let built_in = adapter("Radeon Graphics", Dx12, DeviceType::IntegratedGpu);
        assert_eq!(rank(&built_in), rank(&wanted[0]));
    }

    #[test]
    fn opengl_is_asked_for_only_where_there_is_hardware() {
        assert_eq!(backends(true), Backends::DX12 | Backends::GL);
        assert_eq!(backends(false), Backends::DX12);
    }

    #[test]
    fn the_processor_is_no_hardware_whether_or_not_windows_says_so() {
        // The two that Windows lists on a machine without a graphics card.
        assert!(is_software(0x1414, 0x8c, 0));
        assert!(is_software(0x1414, 0x8c, SOFTWARE));
        // Somebody else's, which only the flag tells.
        assert!(is_software(0x10de, 0x2684, SOFTWARE | 1));
        assert!(!is_software(0x10de, 0x2684, 0));
        assert!(!is_software(0x10de, 0x8c, 1));
        // Microsoft has others, that of a remote desktop for one.
        assert!(!is_software(0x1414, 0x8d, 0));
    }

    #[test]
    fn only_an_adapter_that_can_show_the_window_is_taken_and_the_first_of_equals() {
        let adapters = [
            adapter("Basic", Backend::Dx12, DeviceType::Cpu),
            adapter("Radeon", Backend::Dx12, DeviceType::IntegratedGpu),
            adapter("GeForce", Backend::Dx12, DeviceType::DiscreteGpu),
        ];
        let taken = |blind: &[&str]| {
            let shows = |adapter: &AdapterInfo| !blind.contains(&&*adapter.name);
            foremost(&adapters, shows, AdapterInfo::clone).map(|adapter| &*adapter.name)
        };
        assert_eq!(taken(&[]), Some("Radeon"));
        assert_eq!(taken(&["Radeon"]), Some("GeForce"));
        assert_eq!(taken(&["Radeon", "GeForce"]), Some("Basic"));
        assert_eq!(taken(&["Radeon", "GeForce", "Basic"]), None);
    }

    #[test]
    fn a_computer_without_an_adapter_is_told_so_in_its_language() {
        for language in Language::ALL {
            let none = choose(&[], None, Texts::proof(language)).unwrap_err();
            assert_eq!(proof::stray_besides(&none, &["Windows"]), None, "{none}");
        }
    }
}
