# The blur vanished while the window was maximized

Worked on 2026-12-18. The user tried the second fix on screen and accepted it
(« on va dire que c'est ok »). It was not filmed.

## What the user wants

Windows' own maximize and restore animation stays. Never set
`DWMWA_TRANSITIONS_FORCEDISABLED`: the first fix did, and the user rejected it because
the animation was gone.

## Symptom

Double-clicking the title bar of the ordinary window looked wrong for about 300 ms. On
film, the window lost its blur and turned almost black, then the blur popped back once
the animation was over. The old and the new picture also fade into each other: that part
is Windows' own animation, and any app whose layout changes shows it.

## Cause

GPUI's `WindowBackgroundAppearance::Blurred` uses `SetWindowCompositionAttribute` with
`ACCENT_ENABLE_ACRYLICBLURBEHIND`, an undocumented call. Windows leaves that blur out
while it plays the transition.

## Fix

From Windows 11 22H2 (build 22621), Windows can draw the acrylic itself as a part of the
window: `DWMWA_SYSTEMBACKDROP_TYPE` with `DWMSBT_TRANSIENTWINDOW`. See
`win::has_system_backdrop`, `Hwnd::acrylic` and `open` in `src/window.rs`. Older versions
keep the former blur.

- GPUI 0.3 has no name for acrylic. The window opens with `MicaBackdrop`, which sets no
  accent and leaves the drawing see-through, then `acrylic` changes the kind of backdrop.
- Do not open it with `Opaque`, as the recipe below does for GPUI 0.2: the 0.3 renderer
  then paints a white background.
- No `DwmExtendFrameIntoClientArea`. Others use -1 margins, but GPUI draws through
  DirectComposition, with its own transparency. Margins could also let Windows' caption
  buttons show through ours.

## What it costs

Windows replaces this acrylic with a plain colour while the window is not the active
one. That is documented, and the same in other apps.

## If it still looks wrong

- No blur at all in the active window: try -1 margins, then look for native caption
  buttons behind ours.
- `PrintWindow` does not show these animations. Copy the screen itself (`StretchBlt` from
  the desktop's device context) every 20 ms or so while posting `WM_NCLBUTTONDBLCLK` to
  the window, over a plain backdrop.

## Sources

- Same problem, same approach, in a GPUI project: https://github.com/uthree/design-language/pull/8
- The blur that vanishes: https://github.com/selastingeorge/Win32-Acrylic-Effect
- The kinds of backdrop: https://learn.microsoft.com/en-us/windows/win32/api/dwmapi/ne-dwmapi-dwm_systembackdrop_type
- The plain colour when inactive: https://learn.microsoft.com/en-us/windows/apps/design/style/acrylic
