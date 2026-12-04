use std::{
    fs,
    os::unix::fs::{FileTypeExt, MetadataExt},
    path::{Path, PathBuf},
};

use anyhow::{Result, anyhow, bail, ensure};
use ash::{ext, khr, vk};
use wgpu::{Adapter, Backends, Device, DeviceType, Instance, InstanceDescriptor, Queue};

/// The Linux device identity of a Vulkan adapter, when reported by its driver.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RenderDevice {
    pub render_node: Option<PathBuf>,
    pub pci: Option<String>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DeviceSelector<'a> {
    /// An absolute DRM render-node path, including symlinks to a render node.
    RenderNode(&'a Path),
    /// A PCI address (`dddd:bb:ss.f`), matched case-insensitively.
    Pci(&'a str),
}

impl RenderDevice {
    fn matches(&self, selector: DeviceSelector<'_>) -> bool {
        match selector {
            DeviceSelector::RenderNode(input) => self.render_node.as_deref().is_some_and(|node| {
                input.is_absolute()
                    && (input == node || fs::canonicalize(input).is_ok_and(|path| path == node))
            }),
            DeviceSelector::Pci(input) => self
                .pci
                .as_deref()
                .is_some_and(|pci| pci.eq_ignore_ascii_case(input)),
        }
    }
}

fn adapters() -> Vec<Adapter> {
    let mut descriptor = InstanceDescriptor::new_without_display_handle();
    descriptor.backends = Backends::VULKAN;
    let instance = Instance::new(descriptor);
    let mut adapters = pollster::block_on(instance.enumerate_adapters(Backends::VULKAN));
    adapters.sort_by_key(|adapter| match adapter.get_info().device_type {
        DeviceType::DiscreteGpu => 0,
        DeviceType::IntegratedGpu => 1,
        DeviceType::VirtualGpu => 2,
        DeviceType::Other => 3,
        DeviceType::Cpu => 4,
    });
    adapters
}

pub(crate) fn devices() -> Result<Vec<RenderDevice>> {
    Ok(adapters().iter().map(identity).collect())
}

pub(crate) fn open(
    width: u32,
    height: u32,
    selector: Option<DeviceSelector<'_>>,
) -> Result<(Device, Queue, RenderDevice)> {
    let mut errors = Vec::new();
    for adapter in adapters() {
        let identity = identity(&adapter);
        if selector.is_some_and(|selector| !identity.matches(selector)) {
            continue;
        }
        let info = adapter.get_info();
        match request_device(&adapter, width, height) {
            Ok((device, queue)) => return Ok((device, queue, identity)),
            Err(error) if selector.is_some() => bail!("{}: {error:#}", info.name),
            Err(error) => errors.push(format!("{}: {error:#}", info.name)),
        }
    }
    if let Some(selector) = selector {
        bail!("Vulkan adapter {selector:?} is unavailable");
    }
    if errors.is_empty() {
        bail!("no Vulkan adapter found");
    }
    Err(anyhow!("no usable Vulkan adapter: {}", errors.join(", ")))
}

fn request_device(adapter: &Adapter, width: u32, height: u32) -> Result<(Device, Queue)> {
    let limits = adapter.limits();
    ensure!(
        width.max(height) <= limits.max_texture_dimension_2d,
        "offscreen frame exceeds the adapter's texture limits"
    );
    Ok(pollster::block_on(
        adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("DeskWaifu Live2D"),
            required_limits: wgpu::Limits::default()
                .using_resolution(limits.clone())
                .using_alignment(limits),
            ..Default::default()
        }),
    )?)
}

fn identity(adapter: &Adapter) -> RenderDevice {
    let mut device = RenderDevice {
        render_node: None,
        pci: None,
    };
    if adapter.get_info().device_type == DeviceType::Cpu {
        return device;
    }
    // The guard and our borrowed Adapter keep the Vulkan physical device and its instance
    // alive. The queried data is copied out and no driver resources are modified or destroyed.
    let Some(hal) = (unsafe { adapter.as_hal::<wgpu::hal::api::Vulkan>() }) else {
        return device;
    };
    let shared = hal.shared_instance();
    let instance = shared.raw_instance();
    let capabilities = hal.physical_device_capabilities();
    let mut drm = vk::PhysicalDeviceDrmPropertiesEXT::default();
    let mut pci = vk::PhysicalDevicePCIBusInfoPropertiesEXT::default();
    let mut properties = vk::PhysicalDeviceProperties2::default();
    if capabilities.supports_extension(ext::physical_device_drm::NAME) {
        properties = properties.push_next(&mut drm);
    }
    let has_pci = capabilities.supports_extension(ext::pci_bus_info::NAME);
    if has_pci {
        properties = properties.push_next(&mut pci);
    }
    let physical = hal.raw_physical_device();
    // All structs in the pNext chain are live, writable and supported by this device.
    if shared.instance_api_version() >= vk::API_VERSION_1_1 {
        unsafe { instance.get_physical_device_properties2(physical, &mut properties) };
    } else if shared
        .extensions()
        .contains(&khr::get_physical_device_properties2::NAME)
    {
        let extension =
            khr::get_physical_device_properties2::Instance::new(shared.entry(), instance);
        unsafe { extension.get_physical_device_properties2(physical, &mut properties) };
    } else {
        return device;
    }
    if has_pci {
        device.pci = Some(format!(
            "{:04x}:{:02x}:{:02x}.{:x}",
            pci.pci_domain, pci.pci_bus, pci.pci_device, pci.pci_function
        ));
    }
    if drm.has_render == vk::TRUE
        && let (Ok(major), Ok(minor)) = (
            u32::try_from(drm.render_major),
            u32::try_from(drm.render_minor),
        )
    {
        let sysfs = PathBuf::from(format!("/sys/dev/char/{major}:{minor}"));
        let devnum = libc::makedev(major, minor);
        device.render_node = render_node_in(Path::new("/dev/dri"), |path| {
            fs::metadata(path).is_ok_and(|m| m.file_type().is_char_device() && m.rdev() == devnum)
        });
        if device.pci.is_none()
            && let Ok(parent) = fs::canonicalize(sysfs.join("device"))
            && let Some(name) = parent
                .file_name()
                .and_then(|name| name.to_str())
                .filter(|name| valid_pci(name))
        {
            device.pci = Some(name.to_owned());
        }
    } else if let Some(pci) = &device.pci {
        let sysfs = Path::new("/sys/bus/pci/devices").join(pci).join("drm");
        device.render_node = render_node_in(Path::new("/dev/dri"), |path| {
            let Some(name) = path.file_name() else {
                return false;
            };
            fs::metadata(path).is_ok_and(|m| m.file_type().is_char_device())
                && sysfs.join(name).is_dir()
        });
    }
    device
}

fn render_node_in(dir: &Path, valid: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    fs::read_dir(dir)
        .ok()?
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name();
            let suffix = name.to_str()?.strip_prefix("renderD")?;
            suffix.parse::<u32>().ok()?;
            let path = entry.path();
            valid(&path).then_some(path)
        })
        .min()
}

fn valid_pci(name: &str) -> bool {
    let bytes = name.as_bytes();
    bytes.len() == 12
        && bytes.iter().enumerate().all(|(i, byte)| match i {
            4 | 7 => *byte == b':',
            10 => *byte == b'.',
            _ => byte.is_ascii_hexdigit(),
        })
}
