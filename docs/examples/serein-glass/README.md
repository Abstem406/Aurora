# Serein Glass

A translucent teal theme for Aurora, inspired by the [Serein](https://github.com/hmes98318/serein)
Discord client.

The theme has **no background image of its own**: Aurora's window is transparent
and the panel tints sit over **your desktop wallpaper**. The **frosted blur**
comes from the compositor, which Aurora asks for directly:

- **Wayland**: `ext_background_effect_v1`, supported by niri 26.04+ and other
  compositors that implement the protocol. No per-application window rule is
  needed.
- **KDE on X11**: `_KDE_NET_WM_BLUR_BEHIND_REGION`; enable Plasma's *Blur*
  effect.
- **Other X11 desktops**: no standard blur request. Use a compositor that
  supports one, or lower the transparency.

There is no Windows blur backend: on Windows the main and Friends windows are
**opaque**, and the transparency controls below are hidden. This avoids showing
an unblurred desktop through a translucent window on a platform that cannot
blur it natively.

**Serein Glass Options** has a slider for each part of the window:

- **Transparency** — the global amount, applied to everything.
- **Left panel** — the library sidebar / settings navigation.
- **Center panel** — the main page.
- **Right panel** — the Friends drawer (and the Friends window list).
- **Top bar** — the title/navigation bar.
- **Bottom bar** — the status bar.
- **Cards** — cards and list rows.
- **Buttons & sliders** — buttons, inputs and sliders.
- **Readability** — a minimum panel tint so white text stays legible on bright
  wallpapers (default 40 %; 0 % allows completely clear panels).
- **Text outline** — a thin dark outline around friend names and statuses, so
  they stay readable over bright wallpapers without raising Readability.
- **Glass tint** — the colour of the translucent panels.

Each slider is **extra transparency on top of the global one**: 0 % keeps the
theme's look and 100 % clears that part completely. For example, global
Transparency 60 % + Right panel 100 % leaves the Friends panel completely clear
while the rest stays tinted.

**Glass tint** uses a colour picker/hex field. Choose a dark grey/black for a
neutral glass, or a colour that matches your wallpaper.

Without compositor blur the wallpaper shows through sharply; with it you get
the soft Serein look.
