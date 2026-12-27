//! Frosted glass behind the docks and the widgets panel, drawn by Windows'
//! compositor.
//!
//! It needs a window to itself, so there's one right underneath each window that
//! has glass. It's the owner of the window above it, which keeps the two together.

use crate::peek;
use windows::System::DispatcherQueueController;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{CompositionRoundedRectangleGeometry, Compositor, SpriteVisual};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_USE_HOSTBACKDROPBRUSH, DwmSetWindowAttribute};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::WinRT::Composition::ICompositorDesktopInterop;
use windows::Win32::System::WinRT::{
    CreateDispatcherQueueController, DQTAT_COM_NONE, DQTYPE_THREAD_CURRENT, DispatcherQueueOptions,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, Interface, Result, w};
use windows_numerics::Vector2;

/// One per thread. The compositor needs its queue to stay alive.
pub struct GlassMaker {
    compositor: Compositor,
    _queue: DispatcherQueueController,
}

pub struct Glass {
    hwnd: HWND,
    visual: SpriteVisual,
    shape: CompositionRoundedRectangleGeometry,
    _target: DesktopWindowTarget,
    /// Whether it belongs on screen whenever its dock is visible.
    wanted: bool,
}

impl GlassMaker {
    pub fn new() -> Result<Self> {
        let options = DispatcherQueueOptions {
            dwSize: size_of::<DispatcherQueueOptions>() as u32,
            threadType: DQTYPE_THREAD_CURRENT,
            apartmentType: DQTAT_COM_NONE,
        };
        let queue = unsafe { CreateDispatcherQueueController(options) }?;
        Ok(Self { compositor: Compositor::new()?, _queue: queue })
    }

    /// Creates a hidden glass window.
    pub fn make(&self) -> Result<Glass> {
        let hwnd = create_window()?;
        peek::exempt(hwnd);
        let on = BOOL(1);
        let value = (&raw const on).cast();
        unsafe { DwmSetWindowAttribute(hwnd, DWMWA_USE_HOSTBACKDROPBRUSH, value, 4) }?;

        let interop: ICompositorDesktopInterop = self.compositor.cast()?;
        let target = unsafe { interop.CreateDesktopWindowTarget(hwnd, false) }?;
        let visual = self.compositor.CreateSpriteVisual()?;
        visual.SetBrush(&self.compositor.CreateHostBackdropBrush()?)?;
        let shape = self.compositor.CreateRoundedRectangleGeometry()?;
        visual.SetClip(&self.compositor.CreateGeometricClipWithGeometry(&shape)?)?;
        target.SetRoot(&visual)?;
        Ok(Glass { hwnd, visual, shape, _target: target, wanted: false })
    }
}

fn create_window() -> Result<HWND> {
    unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
    }
    unsafe {
        let instance = GetModuleHandleW(None)?.into();
        let class = WNDCLASSW {
            lpfnWndProc: Some(proc),
            hInstance: instance,
            lpszClassName: w!("TaskbarAppGlass"),
            ..Default::default()
        };
        RegisterClassW(&class); // fails harmlessly after the first time
        CreateWindowExW(
            WS_EX_TOPMOST
                | WS_EX_TOOLWINDOW
                | WS_EX_NOACTIVATE
                | WS_EX_TRANSPARENT
                | WS_EX_NOREDIRECTIONBITMAP,
            class.lpszClassName,
            w!("Taskbar App glass"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance),
            None,
        )
    }
}

impl Glass {
    /// To be the owner of the window that goes on top.
    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    /// All in pixels.
    pub fn place(&mut self, area: RECT, radius: f32, opacity: f32) -> Result<()> {
        let (width, height) = (area.right - area.left, area.bottom - area.top);
        let size = Vector2 { X: width as f32, Y: height as f32 };
        self.visual.SetSize(size)?;
        self.visual.SetOpacity(opacity)?;
        self.shape.SetSize(size)?;
        self.shape.SetCornerRadius(Vector2 { X: radius, Y: radius })?;
        self.wanted = true;
        let flags = SWP_NOACTIVATE | SWP_NOZORDER;
        unsafe { SetWindowPos(self.hwnd, None, area.left, area.top, width, height, flags) }
    }

    /// For when the dock is just a hint.
    pub fn remove(&mut self) {
        self.wanted = false;
        self.set_visible(false);
    }

    pub fn set_visible(&self, visible: bool) {
        let visible = visible && self.wanted;
        unsafe {
            if IsWindowVisible(self.hwnd).as_bool() != visible {
                let _ = ShowWindow(self.hwnd, if visible { SW_SHOWNOACTIVATE } else { SW_HIDE });
            }
        }
    }
}
