//! Applies a matugen/Noctalia palette to Desktop Phoenix.
//!
//! Phoenix embeds all four base themes as one pretty-printed JSON string in
//! `.rodata` and parses it on first use. This replaces the `#rrggbbaa` values
//! of the requested tokens in place before that happens, so no hook or repack
//! is needed and Phoenix updates keep working as long as the asset shape does.
//!
//! `$PHOENIX_HOME/theme.json`:
//!
//! ```json
//! {
//!   "themes": ["darker"],
//!   "colors": {
//!     "app-frame-background": "#101014",
//!     "text-default": "#e6e0e9",
//!     "background-brand": "#6750a4"
//!   }
//! }
//! ```
//!
//! `themes` defaults to `darker`, the theme Phoenix starts with. Values accept
//! `#rgb`, `#rgba`, `#rrggbb` and `#rrggbbaa`; alpha defaults to `ff`.

use std::{
   collections::BTreeMap,
   path::Path,
};

use phoenix_hook::image::Image;
use serde::Deserialize;

/// Start of the embedded Mana theme asset, before its `themes` array.
const MANA: &[u8] = b"{\n  \"name\": \"Mana\",";
/// The asset is ~223 KB on build 2233. Try smaller reads if the segment ends
/// earlier than this.
const READS: [usize; 3] = [512 * 1024, 256 * 1024, 232 * 1024];

#[derive(Deserialize)]
struct Palette {
   #[serde(default)]
   themes: Vec<String>,
   /// System24-style unrounding: patch GPUI's corner-radius shader so every
   /// quad is square. Off by default.
   #[serde(default)]
   square: bool,
   colors: BTreeMap<String, String>,
}

/// Patches the theme asset if `home/theme.json` exists. Called from the loader
/// constructor, before Phoenix parses the asset or starts its threads.
pub fn install(image: &Image<'static>, home: &Path) {
   let path = home.join("theme.json");
   let Ok(raw) = std::fs::read(&path) else {
      return;
   };
   let palette: Palette = match serde_json::from_slice(&raw) {
      Ok(palette) => palette,
      Err(err) => {
         log::warn!("palette: {}: {err}", path.display());
         return;
      }
   };
   if palette.colors.is_empty() {
      return;
   }
   if palette.square {
      unround(image);
   }
   let themes = if palette.themes.is_empty() {
      vec!["darker".to_owned()]
   } else {
      palette.themes.clone()
   };

   let Some(start) = image.find_bytes(MANA).into_iter().next() else {
      log::warn!("palette: the embedded Mana theme was not found");
      return;
   };
   let Some(blob) = READS
      .into_iter()
      .find_map(|len| image.read(start, len))
   else {
      log::warn!("palette: the Mana theme is smaller than expected");
      return;
   };
   let Some(end) = matching(blob, 0) else {
      log::warn!("palette: the Mana theme does not fit in this read");
      return;
   };
   let blob = &blob[..=end];

   for theme in &themes {
      match patch_theme(image, start, blob, theme, &palette.colors) {
         Some(count) => log::info!("palette: {count} colors on {theme}"),
         None => log::warn!("palette: theme {theme} not found"),
      }
   }
}

/// System24 unrounding: every GPUI quad's corners come from
/// `pick_corner_radius`, and clipped layers (avatar masks, rounded clips) from
/// `discord_rounded_rect_sdf`. Both shader bodies are replaced before GPUI
/// compiles the source.
fn unround(image: &Image<'static>) {
   const FLAT_CORNER: &[u8] = b"\n    return 0.0;\n";
   const FLAT_RECT: &[u8] = b"\n    let half_size = rect.zw / 2.0;\n    let center_to_point = p - (rect.xy + half_size);\n    let q = abs(center_to_point) - half_size;\n    return max(q.x, q.y);\n";
   let mut patched = replace_body(image, b"fn pick_corner_radius", FLAT_CORNER);
   patched += replace_body(image, b"fn discord_rounded_rect_sdf", FLAT_RECT);
   patched += replace_body(
      image,
      b"fn quarter_ellipse_sdf",
      b"\n    return max(point.x, point.y);\n",
   );
   log::info!("palette: squared {patched} corner shader(s)");

   let mut strings = 0;
   for addr in image.find_bytes(b"border-radius:50%") {
      // SAFETY: constructor before the style engine parses this string; same
      // length keeps every surrounding offset intact.
      if let Err(err) = unsafe { image.write_code(addr, b"border-radius:0%") } {
         log::warn!("palette: {err}");
      } else {
         strings += 1;
      }
   }
   log::info!("palette: squared {strings} style string(s)");
}

fn replace_body(image: &Image<'static>, signature: &[u8], replacement: &[u8]) -> usize {
   let mut patched = 0;
   for start in image.find_bytes(signature) {
      let Some(signature) = image.read(start, 160) else {
         continue;
      };
      let Some(open) = signature.iter().position(|&byte| byte == b'{') else {
         continue;
      };
      let Some(body) = image.read(start + open, 4096) else {
         continue;
      };
      let Some(close) = matching(body, 0) else {
         continue;
      };
      let mut padded = vec![b' '; close.saturating_sub(1)];
      if padded.len() < replacement.len() {
         continue;
      }
      padded[..replacement.len()].copy_from_slice(replacement);
      // SAFETY: the loader constructor runs before GPUI compiles this shader,
      // and the range is inside a mapped segment.
      match unsafe { image.write_code(start + open + 1, &padded) } {
         Ok(()) => patched += 1,
         Err(err) => log::warn!("palette: unround shader: {err}"),
      }
   }
   patched
}

fn patch_theme(
   image: &Image<'static>,
   base: usize,
   blob: &[u8],
   theme: &str,
   colors: &BTreeMap<String, String>,
) -> Option<usize> {
   let id = format!("\"id\": \"{theme}\"");
   let at = find(blob, id.as_bytes())?;
   let next = find(&blob[at + id.len()..], b"\"id\": \"")
      .map_or(blob.len(), |offset| at + id.len() + offset);
   let object = &blob[at..next];

   let colors_at = patch_section(image, base + at, object, b"\"colors\": {", colors);
   let contrast_at = patch_section(
      image,
      base + at,
      object,
      b"\"high_contrast\": {",
      colors,
   );
   Some(colors_at + contrast_at)
}

fn patch_section(
   image: &Image<'static>,
   base: usize,
   object: &[u8],
   marker: &[u8],
   colors: &BTreeMap<String, String>,
) -> usize {
   let Some(mark) = find(object, marker) else {
      return 0;
   };
   let open = mark + marker.len() - 1;
   let Some(close) = matching(object, open) else {
      return 0;
   };
   let section = &object[..=close];
   let mut applied = 0;

   for (token, value) in colors {
      let Some(hex) = argb(value) else {
         log::warn!("palette: {token} is not a hex color: {value}");
         continue;
      };
      let needle = format!("\"{token}\": \"#");
      let Some(pos) = find(&section[open..], needle.as_bytes()) else {
         continue;
      };
      let at = open + pos + needle.len();
      if section.len() < at + 9
         || !section[at..at + 8].iter().all(u8::is_ascii_hexdigit)
         || section[at + 8] != b'"'
      {
         continue;
      }
      // SAFETY: the loader constructor runs before Phoenix parses this asset
      // or starts threads that read it, and `at` is inside a mapped segment.
      match unsafe { image.write_code(base + at, &hex) } {
         Ok(()) => applied += 1,
         Err(err) => log::warn!("palette: writing {token}: {err}"),
      }
   }
   applied
}

/// Index of the `}` matching the `{` at `open`, skipping braces in strings.
fn matching(bytes: &[u8], open: usize) -> Option<usize> {
   let mut depth = 0usize;
   let mut string = false;
   let mut escaped = false;
   for (index, &byte) in bytes.iter().enumerate().skip(open) {
      if string {
         if escaped {
            escaped = false;
         } else if byte == b'\\' {
            escaped = true;
         } else if byte == b'"' {
            string = false;
         }
         continue;
      }
      match byte {
         b'"' => string = true,
         b'{' => depth += 1,
         b'}' => {
            depth -= 1;
            if depth == 0 {
               return Some(index);
            }
         }
         _ => {}
      }
   }
   None
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
   haystack
      .windows(needle.len())
      .position(|window| window == needle)
}

/// The eight lowercase hex digits `#rrggbbaa` without the `#`.
fn argb(value: &str) -> Option<[u8; 8]> {
   let value = value.trim().strip_prefix('#')?;
   let full = match value.len() {
      3 | 4 => {
         let mut full = String::with_capacity(8);
         for character in value.chars() {
            full.push(character);
            full.push(character);
         }
         if value.len() == 3 {
            full.push_str("ff");
         }
         full
      }
      6 => format!("{value}ff"),
      8 => value.to_owned(),
      _ => return None,
   };
   if !full.bytes().all(|byte| byte.is_ascii_hexdigit()) {
      return None;
   }
   let mut out = [0u8; 8];
   out.copy_from_slice(full.to_ascii_lowercase().as_bytes());
   Some(out)
}
