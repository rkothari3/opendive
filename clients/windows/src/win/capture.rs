use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use opendive_client_core::backend::{Capture, Frame};
use opendive_client_core::privacy::{CapturePlan, TargetBinding, WindowInfo};
use opendive_client_core::protocol::DisplayInfo;
use windows::Foundation::TypedEventHandler;
use windows::Graphics::Capture::{
    Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession,
};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Win32::Foundation::{HMODULE, LPARAM, RECT};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE,
    D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING, D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext,
    ID3D11Multithread, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromWindow,
};
use windows::Win32::System::WinRT::Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, MONITORINFOF_PRIMARY};
use windows::core::{BOOL, Interface};

use super::jpeg::Jpeg;
use super::probe;
use crate::frame::{self, Bgra, Layer, Paint};
use crate::winlist;

const FORMAT: DirectXPixelFormat = DirectXPixelFormat::B8G8R8A8UIntNormalized;
const FIRST_FRAME_WAIT: Duration = Duration::from_secs(2);
const BUFFERS: i32 = 3;

fn err(what: &'static str) -> impl Fn(windows::core::Error) -> String {
    move |e| format!("capture: {what}: {e}")
}

struct D3d {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    winrt: IDirect3DDevice,
}

impl D3d {
    fn new() -> Result<D3d, String> {
        let mut device: Option<ID3D11Device> = None;
        let mut context: Option<ID3D11DeviceContext> = None;
        // SAFETY: out pointers are valid for the call.
        unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
        }
        .map_err(err("D3D11 device"))?;
        let device = device.ok_or("capture: no D3D11 device")?;
        let context = context.ok_or("capture: no D3D11 context")?;
        let guard: ID3D11Multithread = context.cast().map_err(err("D3D11 multithread"))?;
        // SAFETY: a valid context; the call only sets a flag.
        let _ = unsafe { guard.SetMultithreadProtected(true) };
        let dxgi: IDXGIDevice = device.cast().map_err(err("DXGI device"))?;
        // SAFETY: a valid DXGI device.
        let winrt: IDirect3DDevice = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi) }
            .and_then(|i| i.cast())
            .map_err(err("WinRT device"))?;
        Ok(D3d { device, context, winrt })
    }

    fn read(&self, texture: &ID3D11Texture2D, size: SizeInt32) -> Result<Bgra, String> {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: valid out pointer; the staging texture is created, copied,
        // mapped and unmapped on this thread, and read only while mapped.
        unsafe {
            texture.GetDesc(&mut desc);
            desc.Usage = D3D11_USAGE_STAGING;
            desc.BindFlags = 0;
            desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
            desc.MiscFlags = 0;
            let mut staging: Option<ID3D11Texture2D> = None;
            self.device
                .CreateTexture2D(&desc, None, Some(&mut staging))
                .map_err(err("staging texture"))?;
            let staging = staging.ok_or("capture: no staging texture")?;
            self.context.CopyResource(&staging, texture);
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            self.context
                .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                .map_err(err("map"))?;
            let w = (size.Width.max(1) as u32).min(desc.Width);
            let h = (size.Height.max(1) as u32).min(desc.Height);
            let pitch = mapped.RowPitch as usize;
            let row = w as usize * 4;
            let img = if mapped.pData.is_null() || h == 0 || row == 0 || pitch < row {
                Err("capture: short texture readback".into())
            } else {
                let len = pitch * (h as usize - 1) + row;
                let bytes = std::slice::from_raw_parts(mapped.pData as *const u8, len);
                Bgra::from_rows(w, h, pitch, bytes)
            };
            self.context.Unmap(&staging, 0);
            img
        }
    }
}

struct Stream {
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    size: SizeInt32,
    newest: Arc<Mutex<Option<Direct3D11CaptureFrame>>>,
    last: Option<Bgra>,
}

impl Stream {
    fn open(d3d: &D3d, item: GraphicsCaptureItem) -> Result<Stream, String> {
        let size = item.Size().map_err(err("item size"))?;
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&d3d.winrt, FORMAT, BUFFERS, size)
            .map_err(err("frame pool"))?;
        let session = pool.CreateCaptureSession(&item).map_err(err("session"))?;
        let newest = Arc::new(Mutex::new(None::<Direct3D11CaptureFrame>));
        let slot = newest.clone();
        pool.FrameArrived(&TypedEventHandler::new(
            move |pool: windows::core::Ref<Direct3D11CaptureFramePool>, _| {
                let Some(pool) = pool.as_ref() else { return Ok(()) };
                while let Ok(f) = pool.TryGetNextFrame() {
                    let drop = if f.ContentSize().is_ok_and(|s| frame::has_pixels(s.Width, s.Height)) {
                        slot.lock().unwrap_or_else(|e| e.into_inner()).replace(f)
                    } else {
                        Some(f)
                    };
                    if let Some(f) = drop {
                        let _ = f.Close();
                    }
                }
                Ok(())
            },
        ))
        .map_err(err("frame arrived"))?;
        session.StartCapture().map_err(err("start"))?;
        Ok(Stream {
            pool,
            session,
            size,
            newest,
            last: None,
        })
    }

    fn latest(&mut self, d3d: &D3d) -> Result<&Bgra, String> {
        let deadline = Instant::now() + FIRST_FRAME_WAIT;
        loop {
            let newest = self.newest.lock().unwrap_or_else(|e| e.into_inner()).take();
            if let Some(f) = newest {
                let content = f.ContentSize().map_err(err("content size"))?;
                let surface = f.Surface().map_err(err("surface"))?;
                let access: IDirect3DDxgiInterfaceAccess = surface.cast().map_err(err("surface access"))?;
                // SAFETY: the surface wraps a D3D11 texture on our device.
                let texture: ID3D11Texture2D = unsafe { access.GetInterface() }.map_err(err("texture"))?;
                let img = d3d.read(&texture, content);
                let _ = f.Close();
                if content.Width != self.size.Width || content.Height != self.size.Height {
                    self.pool
                        .Recreate(&d3d.winrt, FORMAT, BUFFERS, content)
                        .map_err(err("recreate"))?;
                    self.size = content;
                }
                self.last = Some(img?);
            }
            if self.last.is_some() || Instant::now() >= deadline {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        self.last
            .as_ref()
            .ok_or_else(|| "capture: Windows.Graphics.Capture sent no frame".into())
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}

#[derive(Clone, Copy)]
struct Monitor {
    handle: HMONITOR,
    rect: [i32; 4],
}

unsafe extern "system" fn collect_monitor(m: HMONITOR, _: HDC, _: *mut RECT, lparam: LPARAM) -> BOOL {
    // SAFETY: lparam is the &mut Vec<(HMONITOR, bool, RECT)> passed below.
    let out = unsafe { &mut *(lparam.0 as *mut Vec<(HMONITOR, bool, RECT)>) };
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: valid monitor handle from the enumeration and a sized struct.
    if unsafe { GetMonitorInfoW(m, &mut info) }.as_bool() {
        out.push((m, info.dwFlags & MONITORINFOF_PRIMARY != 0, info.rcMonitor));
    }
    BOOL(1)
}

fn monitors() -> Vec<Monitor> {
    let mut found: Vec<(HMONITOR, bool, RECT)> = Vec::new();
    // SAFETY: the callback only pushes into `found`, which outlives the call.
    let _ = unsafe { EnumDisplayMonitors(None, None, Some(collect_monitor), LPARAM(&mut found as *mut _ as isize)) };
    found.sort_by_key(|(_, primary, r)| (!primary, r.left, r.top));
    found
        .into_iter()
        .map(|(handle, _, r)| Monitor {
            handle,
            rect: [r.left, r.top, r.right, r.bottom],
        })
        .collect()
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Source {
    Monitor(isize, [i32; 4]),
    Window(isize),
}

pub struct WinCapture {
    d3d: D3d,
    jpeg: Jpeg,
    streams: HashMap<Source, Stream>,
    target: Option<TargetBinding>,
    exclude: Vec<String>,
    encoded: Option<(Bgra, Frame)>,
    last_grab: Instant,
}

/// Windows paints its yellow "being captured" frame for as long as a stream is open.
const STREAM_IDLE: Duration = Duration::from_secs(3);

impl WinCapture {
    pub fn new(target: Option<TargetBinding>) -> Result<WinCapture, String> {
        if !GraphicsCaptureSession::IsSupported().unwrap_or(false) {
            return Err("capture: Windows.Graphics.Capture is not supported here (Windows 10 1903 or later)".into());
        }
        if monitors().is_empty() {
            return Err("capture: no monitor".into());
        }
        Ok(WinCapture {
            d3d: D3d::new()?,
            jpeg: Jpeg::new()?,
            streams: HashMap::new(),
            target,
            exclude: excluded_apps(),
            encoded: None,
            last_grab: Instant::now(),
        })
    }

    pub fn exclude(&mut self, names: &str) {
        self.exclude = excluded_names(names);
    }

    fn monitor(&self, display: u32) -> Option<Monitor> {
        let all = monitors();
        if display == 1 && self.target.is_none() {
            // SAFETY: read-only queries; no foreground window gives the primary.
            let active = unsafe { MonitorFromWindow(GetForegroundWindow(), MONITOR_DEFAULTTOPRIMARY) };
            if let Some(m) = all.iter().find(|m| m.handle == active) {
                return Some(*m);
            }
        }
        all.get(display.checked_sub(1)? as usize).copied()
    }

    fn mask_list(&self) -> Vec<([f64; 4], Paint)> {
        let me = crate::shown_in_recordings().then(std::process::id);
        if self.exclude.is_empty() && me.is_none() {
            return Vec::new();
        }
        let mut seen = HashMap::new();
        probe::raw_windows()
            .iter()
            .filter(|w| w.on_screen())
            .filter_map(|w| {
                let (pid, _) = winlist::owner(w);
                if Some(pid) == me {
                    // The overlay is see-through and covers the screen: painting it black would hide everything.
                    let h = probe::hwnd(w.hwnd);
                    return (!probe::is_protected(h) && !probe::is_click_through(h)).then(|| (w.rect(), Paint::Black));
                }
                if *seen.entry(pid).or_insert_with(|| self.excluded(pid)) {
                    Some((w.rect(), Paint::Black))
                } else {
                    probe::is_opaque(probe::hwnd(w.hwnd)).then(|| (w.rect(), Paint::Keep))
                }
            })
            .collect()
    }

    fn interop() -> Result<IGraphicsCaptureItemInterop, String> {
        windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>().map_err(err("interop"))
    }

    fn monitor_stream(&mut self, region: [f64; 4]) -> Result<(&Bgra, [i32; 4]), String> {
        let (x, y) = (region[0] as i32, region[1] as i32);
        let all = monitors();
        let m = *all
            .iter()
            .find(|m| x >= m.rect[0] && y >= m.rect[1] && x < m.rect[2] && y < m.rect[3])
            .ok_or("capture: region outside every display")?;
        self.streams.retain(|k, _| match k {
            Source::Monitor(h, r) => all.iter().any(|m| m.handle.0 as isize == *h && m.rect == *r),
            Source::Window(_) => true,
        });
        let key = Source::Monitor(m.handle.0 as isize, m.rect);
        if !self.streams.contains_key(&key) {
            // SAFETY: a monitor handle from EnumDisplayMonitors.
            let item: GraphicsCaptureItem =
                unsafe { Self::interop()?.CreateForMonitor(m.handle) }.map_err(err("monitor item"))?;
            self.streams.insert(key, Stream::open(&self.d3d, item)?);
        }
        let d3d = &self.d3d;
        let img = self.streams.get_mut(&key).unwrap().latest(d3d)?;
        Ok((img, m.rect))
    }

    fn window_image(&mut self, hwnd: isize) -> Result<&Bgra, String> {
        let key = Source::Window(hwnd);
        if !self.streams.contains_key(&key) {
            // SAFETY: a top-level window handle of the bound target, checked by the caller.
            let item: GraphicsCaptureItem =
                unsafe { Self::interop()?.CreateForWindow(probe::hwnd(hwnd)) }.map_err(err("window item"))?;
            self.streams.insert(key, Stream::open(&self.d3d, item)?);
        }
        let d3d = &self.d3d;
        self.streams.get_mut(&key).unwrap().latest(d3d)
    }

    fn encode(&mut self, img: Bgra, owner: Option<TargetBinding>) -> Result<Frame, String> {
        if let Some((same, f)) = &self.encoded
            && *same == img
            && f.owner == owner
        {
            return Ok(f.clone());
        }
        let small = frame::downscale(img.clone(), frame::MAX_WIDTH);
        let f = Frame {
            jpeg: self.jpeg.encode(&small)?,
            width: small.width,
            height: small.height,
            owner,
        };
        self.encoded = Some((img, f.clone()));
        Ok(f)
    }
}

fn password_mask() -> Vec<([f64; 4], Paint)> {
    let boxes = super::ax::password_boxes();
    boxes.into_iter().map(|r| (r, Paint::Black)).collect()
}

pub fn excluded_apps() -> Vec<String> {
    excluded_names(&std::env::var("OPENDIVE_EXCLUDE_APPS").unwrap_or_default())
}

pub fn is_excluded(pid: u32, names: &[String]) -> bool {
    pid != 0
        && !names.is_empty()
        && probe::image_path(pid).is_none_or(|p| names.iter().any(|n| winlist::exe_matches(&p, n)))
}

pub(super) fn excluded_names(list: &str) -> Vec<String> {
    list.split(',')
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .map(str::to_string)
        .collect()
}

fn intersect(a: [f64; 4], b: [f64; 4]) -> Option<[f64; 4]> {
    let x1 = a[0].max(b[0]);
    let y1 = a[1].max(b[1]);
    let x2 = (a[0] + a[2]).min(b[0] + b[2]);
    let y2 = (a[1] + a[3]).min(b[1] + b[3]);
    (x2 > x1 && y2 > y1).then_some([x1, y1, x2 - x1, y2 - y1])
}

impl Capture for WinCapture {
    fn displays(&self) -> Vec<DisplayInfo> {
        monitors()
            .iter()
            .enumerate()
            .map(|(i, m)| DisplayInfo {
                id: i as u32 + 1,
                width_pt: (m.rect[2] - m.rect[0]) as f64,
                height_pt: (m.rect[3] - m.rect[1]) as f64,
                scale: 1.0,
                origin: [m.rect[0] as f64, m.rect[1] as f64],
            })
            .collect()
    }

    fn display_bounds(&self, display: u32) -> Option<[f64; 4]> {
        let m = self.monitor(display)?;
        Some([
            m.rect[0] as f64,
            m.rect[1] as f64,
            (m.rect[2] - m.rect[0]) as f64,
            (m.rect[3] - m.rect[1]) as f64,
        ])
    }

    fn windows(&self) -> Vec<WindowInfo> {
        probe::windows().into_iter().map(|(_, w)| w).collect()
    }

    fn excluded(&self, pid: u32) -> bool {
        is_excluded(pid, &self.exclude)
    }

    fn idle(&mut self) {
        if self.last_grab.elapsed() >= STREAM_IDLE {
            self.streams.clear();
        }
    }

    fn grab(&mut self, _display: u32, plan: &CapturePlan) -> Result<Frame, String> {
        self.last_grab = Instant::now();
        let Some(keep) = &plan.keep else {
            let before = self.mask_list();
            let (img, rect) = self.monitor_stream(plan.region)?;
            let mut img = frame::crop(img, [rect[0] as f64, rect[1] as f64], plan.region)?;
            let origin = [plan.region[0].max(rect[0] as f64), plan.region[1].max(rect[1] as f64)];
            for list in [before, self.mask_list()] {
                img = frame::mask(img, origin, &list);
            }
            img = frame::mask(img, origin, &password_mask());
            return self.encode(img, None);
        };
        let target = self.target.ok_or("capture: Private mode without a bound target")?;
        if self.excluded(target.pid) {
            return Err("capture: this app is excluded".into());
        }
        let windows = probe::windows();
        let order = winlist::paint_order(&windows, target);
        let mut wanted: Vec<(isize, [f64; 4], [f64; 4])> = Vec::new();
        for (hwnd, rect) in order {
            let (pid, _) = probe::owner_of(probe::hwnd(hwnd));
            if pid != target.pid || probe::start_time(pid) != Some(target.start_time) {
                return Err("capture: a window changed owner".into());
            }
            for k in keep {
                if let Some(part) = intersect(rect, *k) {
                    wanted.push((hwnd, rect, part));
                }
            }
        }
        if wanted.is_empty() {
            return Err("capture: no window of the target app on screen".into());
        }
        let live: Vec<isize> = wanted.iter().map(|(h, _, _)| *h).collect();
        self.streams
            .retain(|k, _| !matches!(k, Source::Window(h) if !live.contains(h)));
        let mut images: Vec<(Bgra, [f64; 4], [f64; 4])> = Vec::new();
        for (hwnd, rect, part) in wanted {
            let img = self.window_image(hwnd)?.clone();
            let (pid, _) = probe::owner_of(probe::hwnd(hwnd));
            if pid != target.pid || probe::start_time(pid) != Some(target.start_time) {
                self.streams.remove(&Source::Window(hwnd));
                continue;
            }
            images.push((img, rect, part));
        }
        if images.is_empty() {
            return Err("capture: no window of the target app on screen".into());
        }
        let layers: Vec<Layer> = images
            .iter()
            .map(|(image, rect, part)| Layer {
                image,
                origin: [rect[0], rect[1]],
                keep: *part,
            })
            .collect();
        let img = frame::composite(plan.region, &layers);
        let img = frame::mask(img, [plan.region[0], plan.region[1]], &password_mask());
        self.encode(img, Some(target))
    }
}
