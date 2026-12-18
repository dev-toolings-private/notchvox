//! The frosted glass under the island: Windows' live blur of whatever is
//! behind the window, cut to the island's exact rounded shape.
//!
//! It is a visual in the window's own lower composition layer, under what GPUI
//! draws. Unlike the window-wide acrylic effects, it takes any smooth outline,
//! and it moves with the window.

use windows::System::{DispatcherQueue, DispatcherQueueController};
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{CompositionRoundedRectangleGeometry, Compositor, SpriteVisual};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Dwm::{DWMWA_USE_HOSTBACKDROPBRUSH, DwmSetWindowAttribute};
use windows::Win32::System::WinRT::Composition::ICompositorDesktopInterop;
use windows::Win32::System::WinRT::{
    CreateDispatcherQueueController, DQTAT_COM_NONE, DQTYPE_THREAD_CURRENT, DispatcherQueueOptions,
};
use windows::core::Interface;
use windows_numerics::Vector2;

pub struct Glass {
    shape: CompositionRoundedRectangleGeometry,
    _visual: SpriteVisual,
    _target: DesktopWindowTarget,
    _compositor: Compositor,
    /// Commits the changes; has to outlive the rest.
    _queue: Option<DispatcherQueueController>,
}

impl Glass {
    /// Call it on the window's thread.
    pub fn new(hwnd: HWND) -> windows::core::Result<Self> {
        unsafe {
            let enable: i32 = 1;
            DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_HOSTBACKDROPBRUSH,
                &enable as *const _ as *const _,
                size_of::<i32>() as u32,
            )?;
            let queue = match DispatcherQueue::GetForCurrentThread() {
                Ok(_) => None,
                Err(_) => Some(CreateDispatcherQueueController(DispatcherQueueOptions {
                    dwSize: size_of::<DispatcherQueueOptions>() as u32,
                    threadType: DQTYPE_THREAD_CURRENT,
                    apartmentType: DQTAT_COM_NONE,
                })?),
            };
            let compositor = Compositor::new()?;
            let target = compositor.cast::<ICompositorDesktopInterop>()?.CreateDesktopWindowTarget(hwnd, false)?;

            let visual = compositor.CreateSpriteVisual()?;
            visual.SetRelativeSizeAdjustment(Vector2 { x: 1.0, y: 1.0 })?;
            visual.SetBrush(&compositor.CreateHostBackdropBrush()?)?;
            let shape = compositor.CreateRoundedRectangleGeometry()?;
            visual.SetClip(&compositor.CreateGeometricClipWithGeometry(&shape)?)?;
            target.SetRoot(&visual)?;

            Ok(Self { shape, _visual: visual, _target: target, _compositor: compositor, _queue: queue })
        }
    }

    /// Moves the glass to this rounded rectangle, in physical client pixels.
    pub fn set_shape(&self, x: f32, y: f32, width: f32, height: f32, radius: f32) {
        let radius = radius.min(width / 2.0).min(height / 2.0);
        let _ = self.shape.SetOffset(Vector2 { x, y });
        let _ = self.shape.SetSize(Vector2 { x: width, y: height });
        let _ = self.shape.SetCornerRadius(Vector2 { x: radius, y: radius });
    }
}
