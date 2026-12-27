//! A frosted backdrop for in-window popups (context menus, combo boxes).
//!
//! egui draws popups inside the same window, so the compositor's window blur
//! (Wayland background-effect, KWin, DWM) cannot blur what is directly behind
//! a menu: it only sees the window as a whole. This keeps a cheap, blurred copy
//! of the app's own framebuffer and paints it under popup rectangles.
//!
//! The window is transparent, so the copy only contains the app's pixels, not
//! the desktop wallpaper. The alpha ramp therefore fades the frost out over
//! glass (the compositor's blurred wallpaper shows through) and keeps it over
//! opaque content (text, covers, artwork). That is enough to blur the game
//! list text that used to be readable through a context menu, without making
//! the whole window a black rectangle: full-screen overlays (the cover viewer)
//! are deliberately skipped.

use egui::{Color32, ColorImage, Context, Id, LayerId, Order, Pos2, Rect, TextureHandle, TextureOptions};
use std::collections::BTreeMap;

const REFRESH: std::time::Duration = std::time::Duration::from_millis(250);
/// Refresh the clean backdrop occasionally while no menu is open, so it
/// follows screen changes (sign-in -> library) without screenshotting often.
const CLEAN_REFRESH: std::time::Duration = std::time::Duration::from_secs(5);
const TARGET_W: usize = 420;

struct Cache {
    /// Blurred copies by popup depth: 0 is the clean window, 1 includes the
    /// lowest menu, 2 the two lowest, and so on. A menu is painted with the
    /// copy that has exactly the menus below it, so a submenu overlapping its
    /// parent blurs the parent menu instead of the original background.
    textures: BTreeMap<usize, TextureHandle>,
    pending: bool,
    pending_depth: Option<usize>,
    last_request: Option<std::time::Instant>,
    /// A popup was on screen last frame, so the next clean frame should be
    /// captured for the next time one opens.
    had_popup: bool,
    /// The app changed (page, sign-in, click, scroll): refresh the copy as
    /// soon as no popup is on screen.
    dirty: bool,
}

static CACHE: std::sync::Mutex<Cache> = std::sync::Mutex::new(Cache {
    textures: BTreeMap::new(),
    pending: false,
    pending_depth: None,
    last_request: None,
    had_popup: false,
    dirty: true,
});

/// Kept for callers; menus no longer need a frame-wide modal notice.
pub fn note_modal(_ctx: &Context) {}

/// The app content changed (sign-in, page/game switch, click, scroll): take a
/// fresh clean copy on the next frame without a popup.
pub fn invalidate() {
    if let Ok(mut cache) = CACHE.lock() {
        cache.dirty = true;
    }
}

/// Paint the frosted backdrop under in-window popups, or keep the copies fresh.
pub fn paint(ctx: &Context, enabled: bool) {
    if !enabled {
        return;
    }
    let content = ctx.content_rect();
    if !content.is_positive() {
        return;
    }

    let rects = popup_rects(ctx, content);

    if rects.is_empty() {
        // Capture a clean frame (no menu in it) right after a menu closes or
        // on startup; while popups stay open, keep the last copies instead of
        // screenshotting the popups themselves every frame.
        let should_capture = {
            let mut cache = CACHE.lock().unwrap();
            let old = cache.last_request.is_none_or(|t| t.elapsed() >= CLEAN_REFRESH);
            if cache.had_popup {
                cache.had_popup = false;
                cache.textures.retain(|k, _| *k == 0);
            }
            if !cache.textures.contains_key(&0) || old || cache.dirty {
                cache.dirty = false;
                true
            } else {
                false
            }
        };
        if should_capture {
            request_capture(ctx, 0);
        }
        return;
    }

    let depth = rects.len();
    let (layers, need_capture) = {
        let mut cache = CACHE.lock().unwrap();
        cache.had_popup = true;
        // We need a copy including the current menus for a future submenu.
        let need_capture = !cache.pending && !cache.textures.contains_key(&depth);
        let mut layers = Vec::with_capacity(rects.len());
        for i in 0..rects.len() {
            if let Some((_, texture)) = cache.textures.range(..=i).next_back() {
                layers.push(texture.id());
            } else {
                break;
            }
        }
        (layers, need_capture)
    };
    if need_capture {
        request_capture(ctx, depth);
    }
    let Some(&base) = layers.first() else { return };
    let radius = ctx.global_style().visuals.window_corner_radius.nw as f32;
    // The first menu sits over the app: one frost layer below all Foreground
    // areas is enough for it.
    let painter = ctx.layer_painter(LayerId::new(Order::Middle, Id::unique("aurora-frost")));
    let texture0 = layers.first().copied().unwrap_or(base);
    paint_rounded(&painter, texture0, content, rects[0].1, radius);
    // Submenus can overlap earlier menus; their blurred backdrop (taken with
    // the menus below) must sit *between* the parent menu and the submenu, not
    // below every menu. Paint it in its own Foreground area and place it right
    // above the previous menu with `set_sublayer`.
    for i in 1..rects.len() {
        let (parent, _) = rects[i - 1];
        let (_, rect) = rects[i];
        let texture = layers.get(i).copied().unwrap_or(base);
        let frost_id = Id::unique(("aurora-frost-fg", i));
        let layer = LayerId::new(Order::Foreground, frost_id);
        egui::Area::new(frost_id)
            .order(Order::Foreground)
            .fixed_pos(content.min)
            .constrain(false)
            .interactable(false)
            .show(ctx, |ui| {
                let (full, _) = ui.allocate_exact_size(content.size(), egui::Sense::hover());
                paint_rounded(&ui.painter_at(full), texture, content, rect, radius);
            });
        ctx.set_sublayer(parent, layer);
    }
}

/// Foreground popup areas (menus, combos) that should get a frosted backdrop,
/// skipping full-screen lightboxes.
fn popup_rects(ctx: &Context, content: Rect) -> Vec<(LayerId, Rect)> {
    let mut rects = Vec::new();
    // Back to front, like egui paints them: a submenu comes after its parent.
    let layers: Vec<LayerId> = ctx.memory(|m| {
        m.layer_ids()
            .filter(|layer| layer.order == Order::Foreground && m.areas().is_visible(layer))
            .collect()
    });
    for layer in layers {
        // Popup menus are egui Areas: their rect lives in the areas memory
        // (the area's response id is `id.with("move")`, not the layer id).
        // Not popups: the window's invisible resize handles and transient
        // notifications (toasts).
        if layer.id == Id::unique("toasts") || layer.id == Id::unique("library-drag-game-preview") {
            continue;
        }
        let Some(area) = ctx.memory(|m| m.area_rect(layer.id)) else { continue };
        let rect = area.intersect(content);
        if !rect.is_positive() || !rect.is_finite() {
            continue;
        }
        // Thin edge strips are resize handles; menus are never this small.
        if rect.width() < 24.0 || rect.height() < 24.0 {
            continue;
        }
        // Full-screen lightboxes are not menus; painting an opaque copy of the
        // framebuffer there caused the old black modal background.
        if rect.width() >= content.width() * 0.9 && rect.height() >= content.height() * 0.9 {
            continue;
        }
        rects.push((layer, rect.expand(1.0).intersect(content)));
    }
    rects
}

fn request_capture(ctx: &Context, depth: usize) {
    let mut cache = CACHE.lock().unwrap();
    if cache.pending {
        return;
    }
    if depth == 0 {
        let stale = cache.last_request.is_none_or(|t| t.elapsed() >= REFRESH);
        if !stale {
            return;
        }
    }
    cache.pending = true;
    cache.pending_depth = Some(depth);
    cache.last_request = Some(std::time::Instant::now());
    drop(cache);

    let ctx2 = ctx.clone();
    ctx.request_screenshot(move |image| {
        let ctx = ctx2;
        // A black buffer (hidden/early frame) would paint black menus.
        let colored = image
            .pixels
            .iter()
            .step_by(16)
            .filter(|p| p.r() > 8 || p.g() > 8 || p.b() > 8)
            .take(8)
            .count();
        let mut cache = CACHE.lock().unwrap();
        cache.pending = false;
        cache.pending_depth = None;
        if colored < 8 {
            return;
        }
        let small = downscale(&image);
        let name = format!("aurora-frost-{depth}");
        let texture = ctx.load_texture(&name, small, TextureOptions::LINEAR);
        if depth == 0 {
            cache.textures.retain(|k, _| *k == 0);
        }
        cache.textures.insert(depth, texture);
        ctx.request_repaint();
    });
}

/// Downscale (which averages away detail), blur, and keep alpha.
fn downscale(src: &ColorImage) -> ColorImage {
    let (sw, sh) = (src.size[0].max(1), src.size[1].max(1));
    let step = (sw as f32 / TARGET_W as f32).ceil().clamp(1.0, 16.0) as usize;
    let w = (sw / step).max(1);
    let h = (sh / step).max(1);
    let mut pixels = Vec::with_capacity(w * h);
    for y in 0..h {
        for x in 0..w {
            let (mut r, mut g, mut b, mut a, mut n) = (0u32, 0u32, 0u32, 0u32, 0u32);
            for sy in 0..step {
                let py = y * step + sy;
                if py >= sh {
                    break;
                }
                for sx in 0..step {
                    let px = x * step + sx;
                    if px >= sw {
                        break;
                    }
                    let p = src.pixels[py * sw + px];
                    r += p.r() as u32;
                    g += p.g() as u32;
                    b += p.b() as u32;
                    a += p.a() as u32;
                    n += 1;
                }
            }
            let n = n.max(1);
            let (r, g, b, a) = (r / n, g / n, b / n, a / n);
            // Keep opaque artwork (alpha path) and light UI details such as
            // text/icons, whose coverage gets averaged down here: their
            // premultiplied brightness still carries their shape. Dark
            // translucent panel tint has no light, so the glass stays clear
            // and the compositor-blurred wallpaper shows through.
            let light = r.max(g).max(b);
            let effective = a.max(light.saturating_mul(4).min(255));
            let out_a = (((effective.saturating_sub(80)) * 255) / 175).min(255);
            let scale = |c: u32| (c * out_a / a.max(1)).min(out_a) as u8;
            pixels.push(Color32::from_rgba_premultiplied(scale(r), scale(g), scale(b), out_a as u8));
        }
    }
    blur(&mut pixels, w, h, 2);
    // Blurring spreads thin light details (text strokes, icons) so their
    // coverage drops. Restore it: the frosted copy has to be opaque enough
    // there to replace the sharp original underneath the menu, while keeping
    // its blurred edge and colour.
    for p in &mut pixels {
        let a = p.a();
        if a == 0 {
            continue;
        }
        let new_a = a.saturating_mul(5).min(255) as u32;
        let r = (p.r() as u32 * new_a / a as u32).min(new_a) as u8;
        let g = (p.g() as u32 * new_a / a as u32).min(new_a) as u8;
        let b = (p.b() as u32 * new_a / a as u32).min(new_a) as u8;
        *p = Color32::from_rgba_premultiplied(r, g, b, new_a as u8);
    }
    ColorImage::new([w, h], pixels)
}

/// Paint the frost through a rounded rectangle, matching the menu frame.
fn paint_rounded(painter: &egui::Painter, texture: egui::TextureId, content: Rect, rect: Rect, radius: f32) {
    let r = radius.min(rect.width() / 2.0).min(rect.height() / 2.0);
    let uv = |p: Pos2| Pos2::new(
        (p.x - content.left()) / content.width().max(1.0),
        (p.y - content.top()) / content.height().max(1.0),
    );
    if r <= 0.5 {
        painter.with_clip_rect(rect).image(texture, content, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
        return;
    }
    let mut pts = Vec::with_capacity(32);
    let corners = [
        (Pos2::new(rect.left() + r, rect.top() + r), std::f32::consts::PI, 1.5 * std::f32::consts::PI),
        (Pos2::new(rect.right() - r, rect.top() + r), 1.5 * std::f32::consts::PI, 2.0 * std::f32::consts::PI),
        (Pos2::new(rect.right() - r, rect.bottom() - r), 0.0, 0.5 * std::f32::consts::PI),
        (Pos2::new(rect.left() + r, rect.bottom() - r), 0.5 * std::f32::consts::PI, std::f32::consts::PI),
    ];
    for (c, a0, a1) in corners {
        for i in 0..=6 {
            let a = a0 + (a1 - a0) * i as f32 / 6.0;
            pts.push(Pos2::new(c.x + r * a.cos(), c.y + r * a.sin()));
        }
    }
    let mut mesh = egui::Mesh::with_texture(texture);
    let center = rect.center();
    mesh.vertices.push(egui::epaint::Vertex { pos: center, uv: uv(center), color: Color32::WHITE });
    for p in &pts {
        mesh.vertices.push(egui::epaint::Vertex { pos: *p, uv: uv(*p), color: Color32::WHITE });
    }
    let n = pts.len() as u32;
    for i in 0..n {
        mesh.add_triangle(0, i + 1, (i + 1) % n + 1);
    }
    painter.add(egui::Shape::mesh(mesh));
}

fn blur(pixels: &mut [Color32], w: usize, h: usize, radius: i32) {
    if radius <= 0 || w == 0 || h == 0 {
        return;
    }
    let mut tmp = vec![Color32::TRANSPARENT; pixels.len()];
    let r = radius;
    for y in 0..h {
        for x in 0..w {
            let (mut rr, mut gg, mut bb, mut aa, mut n) = (0u32, 0u32, 0u32, 0u32, 0u32);
            for dx in -r..=r {
                let px = (x as i32 + dx).clamp(0, w as i32 - 1) as usize;
                let p = pixels[y * w + px];
                rr += p.r() as u32;
                gg += p.g() as u32;
                bb += p.b() as u32;
                aa += p.a() as u32;
                n += 1;
            }
            tmp[y * w + x] = Color32::from_rgba_premultiplied((rr / n) as u8, (gg / n) as u8, (bb / n) as u8, (aa / n) as u8);
        }
    }
    for y in 0..h {
        for x in 0..w {
            let (mut rr, mut gg, mut bb, mut aa, mut n) = (0u32, 0u32, 0u32, 0u32, 0u32);
            for dy in -r..=r {
                let py = (y as i32 + dy).clamp(0, h as i32 - 1) as usize;
                let p = tmp[py * w + x];
                rr += p.r() as u32;
                gg += p.g() as u32;
                bb += p.b() as u32;
                aa += p.a() as u32;
                n += 1;
            }
            pixels[y * w + x] = Color32::from_rgba_premultiplied((rr / n) as u8, (gg / n) as u8, (bb / n) as u8, (aa / n) as u8);
        }
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downscale_keeps_faint_text_and_drops_dark_glass_tint() {
        // 40x40 image: dark translucent panel tint (black alpha 60) with a
        // thin bright text stroke (white alpha 120) far to the right.
        let size = [40usize, 40];
        let mut pixels = vec![Color32::from_rgba_premultiplied(0, 0, 0, 60); 40 * 40];
        for y in 0..40 {
            for x in 35..37 {
                pixels[y * 40 + x] = Color32::from_rgba_premultiplied(120, 120, 120, 120);
            }
        }
        let small = downscale(&ColorImage::new(size, pixels));
        let a_at = |x: usize| small.pixels[20 * 40 + x].a();
        assert_eq!(a_at(5), 0, "plain dark glass must stay clear");
        assert!(a_at(36) > 150, "faint white text must stay opaque, got {}", a_at(36));
    }

    #[test]
    fn finds_foreground_popup_areas() {
        let ctx = Context::default();
        let mut output = ctx.run_ui(egui::RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(800.0, 600.0))), ..Default::default() }, |ui| {
            let ctx = ui.ctx().clone();
            ui.label("content");
            let menu = Rect::from_min_size(Pos2::new(200.0, 150.0), egui::vec2(180.0, 220.0));
            egui::Area::new(Id::unique("test-menu"))
                .order(Order::Foreground)
                .fixed_pos(menu.min)
                .show(&ctx, |ui| {
                    ui.set_min_size(menu.size());
                    ui.label("menu");
                });
            let content = ctx.content_rect();
            let rects = popup_rects(&ctx, content);
            assert_eq!(rects.len(), 1, "{rects:?}");
            assert!((rects[0].1.width() - 182.0).abs() < 2.0, "{:?}", rects[0].1);
        });
        output.textures_delta.clear();
    }
}
