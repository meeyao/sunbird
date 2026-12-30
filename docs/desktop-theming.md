# Desktop theming (Linux)

Phoenix desktop is the native Rust client drawn with GPUI, not the Electron/web
renderer. There is no DOM, no CSS and no stylesheet loader. Sunbird theming is
therefore a **load-time asset patch**: the loader rewrites colors and shader
source that Phoenix embeds in its own binary, before Phoenix parses or compiles
them.

This is the mechanism behind the `feature/desktop-palette` branch and the
**Sunbird (Matugen)** launcher entry. The official **Sunbird** entry keeps the
stock loader and is untouched.

## Flow

```text
Noctalia / matugen template ──> $PHOENIX_HOME/theme.json
                                        │
                          loader constructor (crates/loader)
                                        │
                          runtime-desktop::prepare(home)
                                        │
                          palette::install(&image, &home)
                                        │
                     Phoenix parses the Mana theme / compiles GPUI shaders
```

`palette::install` runs from the loader's constructor, before Phoenix reads the
embedded assets or starts its threads. `PHOENIX_HOME` defaults to
`$XDG_DATA_HOME/discord-phoenix/sunbird`
(`~/.local/share/discord-phoenix/sunbird`).

## `theme.json`

`$PHOENIX_HOME/theme.json` is read once per launch. A palette change needs a
client restart; there is no hot reload.

Newer Phoenix builds start on the `midnight` theme, not `darker`, so the
shipped presets list both. Check `appearance: first frame's theme theme=...` in
the log before blaming the palette.

```json
{
  "themes": ["darker"],
  "square": true,
  "colors": {
    "app-frame-background": "#292114",
    "chat-background": "#372c1b",
    "text-default": "#f3f2f2",
    "background-brand": "#fcb84f",
    "status-online": "#7bd88f"
  }
}
```

- `themes` defaults to `["darker"]`, the base theme Phoenix started with before
  `midnight` became the default. Patches every listed id; the presets use
  `["midnight", "darker"]`.
- `colors` maps theme token names to `#rgb`, `#rgba`, `#rrggbb` or `#rrggbbaa`
  values. Alpha defaults to `ff`. Only listed tokens change.
- `square` is the system24-style unrounding flag (see below). Off by default.

The Noctalia template maps its roles to these tokens. `docs/sunbird-system24.json`
is the system24 preset for the template engine (flat surfaces, code/syntax
colors, `"square": true`); its `{{colors.*}}` placeholders are filled in by
Noctalia when it renders `theme.json`.

## Palette patching

Phoenix embeds all base themes as one pretty-printed JSON asset
(`{"name": "Mana", "themes": [...]}`, ~223 KB on build 2233) in `.rodata`. The
loader:

1. finds the asset by its `{\n  "name": "Mana",` marker,
2. finds the theme object by `"id": "<theme>"`,
3. walks its `colors` and `high_contrast` objects and replaces the `#rrggbbaa`
   bytes **in place** with `Image::write_code`,
4. logs `palette: N colors on <theme>`.

The value length is fixed (`#rrggbbaa`), so no offset or size changes. Missing
tokens are skipped, which keeps a partial palette safe across builds. If the
asset or a theme id disappears, the loader logs a warning and leaves the client
alone.

Because the patch is before parsing, the colors are ordinary Mana theme values:
no hooks, no redraws and no repack.

## Build expiry

Alpha builds refuse to run 14 days after their build stamp. The loader's
`config::patch_build_expiry` (on by default in `launcher.conf`) rewrites
`build_expiry`'s state to its own "not expiring" tail, so a pinned build keeps
working. The log shows `build expiry: off`. Without it, the client shows
`This build expires in N days` and eventually `Build expired`.

## Square mode

`"square": true` replaces shader function bodies in the embedded GPUI shader
source before GPUI compiles it:

| function | replacement |
|---|---|
| `pick_corner_radius` | `return 0.0;` |
| `discord_rounded_rect_sdf` | rectangle signed-distance function |
| `quarter_ellipse_sdf` | `return max(point.x, point.y);` |

The bodies are padded with spaces to the original length, so all following
offsets stay valid. It also rewrites the embedded `border-radius:50%` style
strings to `border-radius:0%` (same length); build 2233 has one such string.

Expected log lines on the 2.0.x stable build (2.0.101652):

```text
palette: squared 10 corner shader(s)
palette: squared 0 style string(s)
palette: 107 colors on midnight
palette: 107 colors on darker
```

Discord Phoenix 2.0.x is a folder install (`~/.local/opt/discord-phoenix`,
binary at `bin/discord-phoenix`), not an AppImage. The modded launcher runs a
patched copy under `~/.local/share/sunbird-matugen/app-<version>/`.

What square mode does **not** reach: SVG path icons keep their own shape, and
avatars/guild icons and the rail home button are not drawn by these shaders.

## Asset patches outside the loader

Two things are baked into the binary hard enough that an in-memory asset
rewrite is not enough. Both are build-specific and must be reapplied after
extracting a new AppImage.

### Embedded fonts

Phoenix embeds its own TTFs (gg sans, gg sans mono, ABC Ginto Nord, ABC Ginto
Discord Nord) and asks for them by family name, so system font aliases do not
change channel names or other embedded-font UI. `sunbird/scripts/patch-fonts.py`
parses the binary for sfnt tables, keeps the UI families, and overwrites each
face with a renamed Hack subset (ASCII, Latin-1, punctuation) in place. It
scans rather than using fixed offsets:

```sh
sunbird/scripts/patch-fonts.py --list path/to/discord-phoenix   # report
sunbird/scripts/patch-fonts.py        path/to/discord-phoenix   # patch
```

### BlobMask avatars and guild icons

`mana_gpui::components::blob_mask` rasterizes the avatar/guild-icon squircle on
the CPU in `blob_mask/raster.rs`; it never goes through the GPUI corner
shaders. The build-2233 workaround forces the mask coverage byte to 255 in the
fill routine:

```text
# file offset == VA for the .text segment of this PIE
0x142398e3: 42 0f b6 04 30   movzx eax, byte ptr [rax+r14]
         -> b8 ff 00 00 00   mov eax, 255
```

Five bytes, same length. `tools/square-blob.py` finds the site by pattern and
confirms it through the ELF program headers (the `divss` divisor must be
`255.0`), so a new build needs no offset update. This squares member/DM/message avatars and guild
icons, but not the rail home button background or the SVG status dots.

On 2.0.x (2.0.101652) the rasterizer's byte pattern changed and the script
reports `mask coverage site not found`: avatars and guild icons stay round
until the new routine is located.

## Generating the palette

The palette must come from the same source as the running Vesktop theme:
Noctalia's active scheme, not an independent `matugen` run (which may resolve a
different wallpaper and produce a different palette).

- Noctalia renders the template on wallpaper/scheme changes; the entry points
  `$PHOENIX_HOME/theme.json` at the rendered output.
- To switch presets, point `theme.json` at the rendered preset (symlink) and
  restart the client.
- This Noctalia version writes `$HOME` literally in template output paths.
  Configure absolute paths and keep the real file symlinked where Noctalia
  writes, otherwise the client reads the wrong file.
- `theme-system24.json` is the preset used by the launcher: flat
  `surface`/`surface_variant` layers, code tokens, status colors, square.

## Limitations

- system24's **layout** rules (top bar, small user panel, gaps/borders, custom
  icon) are BetterDiscord DOM/CSS rules and do not exist in the native client.
  The port covers palette, code/status colors, unrounding and fonts.
- Some status dots (asset-drawn) and the rail home button stay round.
- The font and BlobMask patches are tied to the AppImage build; the palette
  patch is marker-based and survives builds as long as the asset shape does.
- Upstream 0.8.9 has native theming (`themes/*.theme.css` / `.theme.json`),
  but its `--radius-scale` Scene hook only scales radii below 24px, so large
  circles (avatars) stay round and the embedded Mana + shader patch is still
  what gives the full system24 look. A smaller upstreamable piece would be the
  palette asset patch in `runtime-desktop`, not the asset-level font/BlobMask
  workarounds.
