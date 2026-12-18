//! A tiny, allowlisted file loader for the artwork the user picks.
//!
//! Aurora deliberately does not install egui's `file://` loader: a profile,
//! a chat message or a store page must never be able to read arbitrary local
//! files. Custom artwork still has to be shown, so it goes through this
//! scheme instead, which only ever reads:
//!
//! * `<config>/custom-art/<app>/<kind>.<ext>` (picked in Properties →
//!   Customization), and
//! * `<Steam>/userdata/<account>/config/grid/<appid><suffix>` (the grid art
//!   the official client already saved for a non-Steam shortcut).
//!
//! Every component is validated, symlinks are refused, and the canonical path
//! must stay inside the expected root.

use egui::load::{Bytes, BytesLoadResult, BytesLoader, BytesPoll, LoadError};
use std::path::Path;
use std::sync::Arc;

/// The scheme used by [`custom_url`] and [`steam_grid_url`].
pub const SCHEME: &str = "aurora-art://";

/// Cap for a user-picked picture (matches `MAX_CUSTOM_ART_BYTES`).
pub const MAX_BYTES: u64 = 16 * 1024 * 1024;

/// URL of the artwork the user picked for `app` (saved as `<kind>.<ext>`).
pub fn custom_url(app: model::AppId, kind: &str, ext: &str) -> String {
    format!("{SCHEME}custom/{app}/{kind}.{ext}")
}

/// URL of a grid image the official Steam client saved for a shortcut.
pub fn steam_grid_url(account: &str, file: &str) -> String {
    format!("{SCHEME}steamgrid/{account}/{file}")
}

/// Register the loader with an egui context (idempotent).
pub fn install(ctx: &egui::Context) {
    if !ctx.is_loader_installed(CustomArtLoader::ID) {
        ctx.add_bytes_loader(Arc::new(CustomArtLoader));
    }
}

struct CustomArtLoader;

impl CustomArtLoader {
    const ID: &'static str = egui::generate_loader_id!(CustomArtLoader);
}

impl BytesLoader for CustomArtLoader {
    fn id(&self) -> &str {
        Self::ID
    }

    fn load(&self, _ctx: &egui::Context, uri: &str) -> BytesLoadResult {
        let Some(rest) = uri.strip_prefix(SCHEME) else {
            return Err(LoadError::NotSupported);
        };
        let (bytes, mime) = serve(rest).map_err(LoadError::Loading)?;
        Ok(BytesPoll::Ready { size: None, bytes: Bytes::from(bytes), mime: Some(mime.to_string()) })
    }

    fn forget(&self, _uri: &str) {}

    fn forget_all(&self) {}

    fn byte_size(&self) -> usize {
        0
    }
}

/// `custom/<app>/<kind>.<ext>` or `steamgrid/<account>/<file>`.
fn serve(rest: &str) -> Result<(Vec<u8>, &'static str), String> {
    let mut parts = rest.split('/');
    match parts.next() {
        Some("custom") => {
            let app = parts.next().ok_or_else(|| "missing app id".to_string())?;
            let file = parts.next().ok_or_else(|| "missing file".to_string())?;
            if parts.next().is_some() {
                return Err("unexpected path".into());
            }
            let app: model::AppId = app.parse().map_err(|_| "invalid app id".to_string())?;
            let (kind, name, mime) = split_image(file)?;
            if !matches!(kind, "capsule" | "hero" | "logo") {
                return Err("invalid artwork kind".into());
            }
            let root = client::store::config_dir().join("custom-art");
            let path = read_inside(&root.join(app.to_string()), &root, &name)?;
            Ok((path, mime))
        }
        Some("steamgrid") => {
            let account = parts.next().ok_or_else(|| "missing account".to_string())?;
            let file = parts.next().ok_or_else(|| "missing file".to_string())?;
            if parts.next().is_some() {
                return Err("unexpected path".into());
            }
            if account.is_empty() || !account.bytes().all(|b| b.is_ascii_digit()) {
                return Err("invalid account".into());
            }
            let (stem, name, mime) = split_image(file)?;
            if !stem.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') {
                return Err("invalid grid file".into());
            }
            let steam = local::find_steam_root().ok_or_else(|| "Steam not found".to_string())?;
            let root = steam.join("userdata").join(account).join("config").join("grid");
            let path = read_inside(&root, &root, &name)?;
            Ok((path, mime))
        }
        _ => Err("unknown artwork source".into()),
    }
}

/// Split `<stem>.<ext>`, rejecting anything that is not a plain image name.
/// Returns `(stem, "<stem>.<lowercased ext>", mime)`.
fn split_image(file: &str) -> Result<(&str, String, &'static str), String> {
    let (stem, ext) = file.rsplit_once('.').ok_or_else(|| "missing extension".to_string())?;
    if stem.is_empty() || stem == "." || stem == ".." || stem.contains('/') || stem.contains('\\') {
        return Err("invalid file name".into());
    }
    let ext = ext.to_ascii_lowercase();
    let mime = match ext.as_str() {
        "png" => "image/png",
        "webp" => "image/webp",
        "jpg" | "jpeg" => "image/jpeg",
        _ => return Err("unsupported image type".into()),
    };
    Ok((stem, format!("{stem}.{ext}"), mime))
}

/// Read `name` from `dir`, refusing symlinks and anything that canonicalizes
/// outside `root`.
fn read_inside(dir: &Path, root: &Path, name: &str) -> Result<Vec<u8>, String> {
    if name.contains('/') || name.contains('\\') || name.contains("..") {
        return Err("invalid file name".into());
    }
    let path = dir.join(name);
    let meta = std::fs::symlink_metadata(&path).map_err(|_| "artwork not found".to_string())?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err("artwork is not a regular file".into());
    }
    if meta.len() > MAX_BYTES {
        return Err("artwork is too large".into());
    }
    let root = std::fs::canonicalize(root).map_err(|_| "artwork folder missing".to_string())?;
    let path = std::fs::canonicalize(&path).map_err(|_| "artwork not found".to_string())?;
    if !path.starts_with(&root) {
        return Err("artwork outside its folder".into());
    }
    let bytes = std::fs::read(&path).map_err(|_| "artwork could not be read".to_string())?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err("artwork is too large".into());
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_traversal_and_unknown_sources() {
        for bad in [
            "",
            "other/1/capsule.png",
            "custom/../../etc/passwd",
            "custom/abc/capsule.png",
            "custom/1/../../capsule.png",
            "custom/1/capsule.png/extra",
            "custom/1/secret.png",
            "custom/1/capsule.exe",
            "custom/1/nested/capsule.png",
            "steamgrid/../../x/1.png",
            "steamgrid/notanumber/1.png",
            "steamgrid/1/../../1.png",
            "steamgrid/1/1.png/extra",
        ] {
            assert!(serve(bad).is_err(), "should reject {bad:?}");
        }
    }

    #[test]
    fn builds_urls_with_the_right_scheme() {
        assert_eq!(custom_url(123, "capsule", "png"), "aurora-art://custom/123/capsule.png");
        assert_eq!(steam_grid_url("42", "123_hero.jpg"), "aurora-art://steamgrid/42/123_hero.jpg");
    }

    #[test]
    fn split_image_normalizes_the_extension() {
        assert_eq!(split_image("capsule.JPG").unwrap().1, "capsule.jpg");
        assert_eq!(split_image("1_hero.webp").unwrap().1, "1_hero.webp");
        assert!(split_image("capsule").is_err());
        assert!(split_image("..png").is_err());
    }
}
