//! Embedded asset bundle (`CloakAssets`: 1,830+ Lucide SVGs + 38 official brand PNGs)
//! and shared brand marks, 13-block Regents Crown, Ethereum zkAPI circle, and Settings squircles.

use gpui_kit::assets::AllAssets;
pub use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::*;
use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

macro_rules! logo_entry {
    ($file:literal) => {
        (
            concat!("logos/", $file),
            include_bytes!(concat!(
                "../../../../app/Sources/RegentsCloak/Resources/Logos/",
                $file
            ))
            .as_slice(),
        )
    };
}

/// All 38 official Cloak brand PNGs compiled into the binary (zero runtime filesystem lookups).
const BRAND_LOGO_ASSETS: &[(&str, &[u8])] = &[
    logo_entry!("akashml.png"),
    logo_entry!("antseed.png"),
    logo_entry!("arkhai.png"),
    logo_entry!("aztec.png"),
    logo_entry!("base.png"),
    logo_entry!("bio.png"),
    logo_entry!("boundless.png"),
    logo_entry!("chutes.png"),
    logo_entry!("darkbloom-wordmark.png"),
    logo_entry!("darkbloom.png"),
    logo_entry!("deepinfra.png"),
    logo_entry!("engy.png"),
    logo_entry!("imd.png"),
    logo_entry!("malibu.png"),
    logo_entry!("molecule.png"),
    logo_entry!("near.png"),
    logo_entry!("opengradient-dark.png"),
    logo_entry!("opengradient-light.png"),
    logo_entry!("openrouter-dark.png"),
    logo_entry!("openrouter-light.png"),
    logo_entry!("orbio.png"),
    logo_entry!("pearl.png"),
    logo_entry!("phala.png"),
    logo_entry!("poidh.png"),
    logo_entry!("prime.png"),
    logo_entry!("privacy-pools.png"),
    logo_entry!("qwen.png"),
    logo_entry!("railgun.png"),
    logo_entry!("seal.png"),
    logo_entry!("surplus.png"),
    logo_entry!("tacit.png"),
    logo_entry!("taskmarket.png"),
    logo_entry!("techtree.png"),
    logo_entry!("tempo.png"),
    logo_entry!("thinking-machines.png"),
    logo_entry!("venice.png"),
    logo_entry!("yukon.png"),
    logo_entry!("zcash.png"),
];

/// Composite GPUI `AssetSource` serving all 38 embedded brand PNGs at `logos/<name>.png`
/// and delegating `icons/**/*.svg` (1,830+ Lucide icons) to `gpui_kit::assets::AllAssets`.
#[derive(Clone, Copy, Debug, Default)]
pub struct CloakAssets;

impl AssetSource for CloakAssets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if path.is_empty() {
            return Ok(None);
        }
        if let Some((_, bytes)) = BRAND_LOGO_ASSETS.iter().find(|(p, _)| *p == path) {
            return Ok(Some(Cow::Borrowed(bytes)));
        }
        AllAssets.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut out: Vec<SharedString> = BRAND_LOGO_ASSETS
            .iter()
            .filter(|&&(p, _)| p.starts_with(path))
            .map(|&(p, _)| p.into())
            .collect();
        out.extend(AllAssets.list(path)?);
        Ok(out)
    }
}

/// Official bundled brand artwork matching Cloak Stable `ProviderMarks.swift` (`BrandLogoAsset`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BrandLogo {
    Near,
    Phala,
    Boundless,
    Venice,
    Surplus,
    Chutes,
    Orbio,
    OpenGradient,
    Prime,
    OpenRouter,
    Pearl,
    Engy,
    DeepInfra,
    AkashMl,
    Malibu,
    Darkbloom,
    DarkbloomWordmark,
    Antseed,
    Taskmarket,
    Poidh,
    Arkhai,
    Yukon,
    Bio,
    Molecule,
    Imd,
    PrivacyPools,
    Railgun,
    Zcash,
    Aztec,
    Techtree,
    Tempo,
    Base,
    Qwen,
    ThinkingMachines,
    Tacit,
    Seal,
}

impl BrandLogo {
    /// Embedded `CloakAssets` path (`logos/<name>.png`) with dark/light switching for
    /// `OpenGradient` and `OpenRouter`.
    pub const fn asset_path(self, is_dark: bool) -> &'static str {
        match self {
            Self::Near => "logos/near.png",
            Self::Phala => "logos/phala.png",
            Self::Boundless => "logos/boundless.png",
            Self::Venice => "logos/venice.png",
            Self::Surplus => "logos/surplus.png",
            Self::Chutes => "logos/chutes.png",
            Self::Orbio => "logos/orbio.png",
            Self::OpenGradient if is_dark => "logos/opengradient-dark.png",
            Self::OpenGradient => "logos/opengradient-light.png",
            Self::Prime => "logos/prime.png",
            Self::OpenRouter if is_dark => "logos/openrouter-dark.png",
            Self::OpenRouter => "logos/openrouter-light.png",
            Self::Pearl => "logos/pearl.png",
            Self::Engy => "logos/engy.png",
            Self::DeepInfra => "logos/deepinfra.png",
            Self::AkashMl => "logos/akashml.png",
            Self::Malibu => "logos/malibu.png",
            Self::Darkbloom => "logos/darkbloom.png",
            Self::DarkbloomWordmark => "logos/darkbloom-wordmark.png",
            Self::Antseed => "logos/antseed.png",
            Self::Taskmarket => "logos/taskmarket.png",
            Self::Poidh => "logos/poidh.png",
            Self::Arkhai => "logos/arkhai.png",
            Self::Yukon => "logos/yukon.png",
            Self::Bio => "logos/bio.png",
            Self::Molecule => "logos/molecule.png",
            Self::Imd => "logos/imd.png",
            Self::PrivacyPools => "logos/privacy-pools.png",
            Self::Railgun => "logos/railgun.png",
            Self::Zcash => "logos/zcash.png",
            Self::Aztec => "logos/aztec.png",
            Self::Techtree => "logos/techtree.png",
            Self::Tempo => "logos/tempo.png",
            Self::Base => "logos/base.png",
            Self::Qwen => "logos/qwen.png",
            Self::ThinkingMachines => "logos/thinking-machines.png",
            Self::Tacit => "logos/tacit.png",
            Self::Seal => "logos/seal.png",
        }
    }

    /// Rounded-square tile clip matching `BrandLogoAsset.clipsTile` in `ProviderMarks.swift`.
    pub const fn clips_tile(self) -> bool {
        matches!(
            self,
            Self::Near
                | Self::Phala
                | Self::Venice
                | Self::Surplus
                | Self::Malibu
                | Self::Taskmarket
                | Self::Poidh
                | Self::Yukon
                | Self::Bio
                | Self::Imd
                | Self::Techtree
        )
    }

    /// Light-tile hairline border matching `BrandLogoAsset.hasLightTile` in `ProviderMarks.swift`.
    pub const fn has_light_tile_border(self) -> bool {
        matches!(self, Self::Venice | Self::Surplus | Self::Imd)
    }

    /// Monochrome template marks in `ProviderMarks.swift` (dark ink on transparent background).
    pub const fn is_template(self) -> bool {
        matches!(
            self,
            Self::Boundless
                | Self::Chutes
                | Self::Prime
                | Self::Pearl
                | Self::AkashMl
                | Self::DarkbloomWordmark
                | Self::Antseed
                | Self::Arkhai
                | Self::Molecule
                | Self::PrivacyPools
                | Self::Tempo
                | Self::Base
                | Self::Qwen
                | Self::ThinkingMachines
        )
    }

    /// Crisp Lucide fallback icon if an embedded raster asset is unavailable.
    pub const fn fallback_icon(self) -> LucideIcon {
        match self {
            Self::Darkbloom | Self::DarkbloomWordmark => LucideIcon::Zap,
            Self::Antseed => LucideIcon::Globe,
            Self::Malibu => LucideIcon::Cpu,
            Self::Taskmarket => LucideIcon::Briefcase,
            Self::Poidh => LucideIcon::CircleCheck,
            Self::Arkhai => LucideIcon::Server,
            Self::Yukon => LucideIcon::Compass,
            Self::Bio | Self::Molecule => LucideIcon::Atom,
            Self::Imd | Self::Techtree => LucideIcon::Network,
            Self::PrivacyPools | Self::Railgun | Self::Aztec | Self::Tacit | Self::Seal => {
                LucideIcon::Shield
            }
            Self::Zcash => LucideIcon::ShieldCheck,
            Self::Pearl => LucideIcon::Sparkles,
            Self::OpenGradient => LucideIcon::ShieldCheck,
            _ => LucideIcon::LayoutGrid,
        }
    }
}

/// Renders a Lucide SVG icon at an explicit pixel size.
pub fn lucide_icon(icon: LucideIcon, size_px: f32) -> Icon {
    Icon::new(icon)
        .w(px(size_px))
        .h(px(size_px))
        .flex_shrink_0()
}

fn raw_logo_bytes(path: &str) -> Option<&'static [u8]> {
    BRAND_LOGO_ASSETS
        .iter()
        .find(|(p, _)| *p == path)
        .map(|(_, bytes)| *bytes)
}

fn crc32_ieee(parts: &[&[u8]]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for part in parts {
        for &byte in *part {
            crc ^= u32::from(byte);
            for _ in 0..8 {
                let mask = (crc & 1).wrapping_neg();
                crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
            }
        }
    }
    !crc
}

fn adler32(data: &[u8]) -> u32 {
    const MOD: u32 = 65_521;
    let mut s1 = 1u32;
    let mut s2 = 0u32;
    for &b in data {
        s1 = (s1 + u32::from(b)) % MOD;
        s2 = (s2 + s1) % MOD;
    }
    (s2 << 16) | s1
}

fn push_png_chunk(out: &mut Vec<u8>, tag: &[u8; 4], payload: &[u8]) {
    out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    out.extend_from_slice(tag);
    out.extend_from_slice(payload);
    out.extend_from_slice(&crc32_ieee(&[tag, payload]).to_be_bytes());
}

/// Encodes an 8-bit RGBA image into a valid PNG using uncompressed DEFLATE stored blocks
/// (RFC 1950/1951/2083) so template PNGs tint cleanly with zero extra crate dependencies.
fn encode_rgba_png_stored(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    let row_bytes = (width as usize) * 4;
    let mut scanlines = Vec::with_capacity((height as usize) * (row_bytes + 1));
    for row in rgba.chunks_exact(row_bytes) {
        scanlines.push(0u8);
        scanlines.extend_from_slice(row);
    }
    let total_chunks = scanlines.len().div_ceil(65_535).max(1);
    let mut zlib = Vec::with_capacity(2 + scanlines.len() + total_chunks * 5 + 4);
    zlib.extend_from_slice(&[0x78, 0x01]);
    for (idx, chunk) in scanlines.chunks(65_535).enumerate() {
        let is_last = u8::from(idx + 1 == total_chunks);
        let len = chunk.len() as u16;
        zlib.push(is_last);
        zlib.extend_from_slice(&len.to_le_bytes());
        zlib.extend_from_slice(&(!len).to_le_bytes());
        zlib.extend_from_slice(chunk);
    }
    zlib.extend_from_slice(&adler32(&scanlines).to_be_bytes());

    let mut ihdr = [0u8; 13];
    ihdr[0..4].copy_from_slice(&width.to_be_bytes());
    ihdr[4..8].copy_from_slice(&height.to_be_bytes());
    ihdr[8] = 8;
    ihdr[9] = 6;

    let mut png = Vec::with_capacity(8 + 25 + 12 + zlib.len() + 12);
    png.extend_from_slice(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]);
    push_png_chunk(&mut png, b"IHDR", &ihdr);
    push_png_chunk(&mut png, b"IDAT", &zlib);
    push_png_chunk(&mut png, b"IEND", &[]);
    png
}

type TintedLogoMap = HashMap<(BrandLogo, bool), Arc<Image>>;

fn template_tinted_image(
    logo: BrandLogo,
    is_dark: bool,
    svg_renderer: SvgRenderer,
) -> Option<Arc<Image>> {
    static CACHE: OnceLock<Mutex<TintedLogoMap>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(guard) = cache.lock()
        && let Some(hit) = guard.get(&(logo, is_dark))
    {
        return Some(Arc::clone(hit));
    }
    let raw = raw_logo_bytes(logo.asset_path(is_dark))?;
    let decoded = Image::from_bytes(ImageFormat::Png, raw.to_vec())
        .to_image_data(svg_renderer)
        .ok()?;
    let dims = decoded.size(0);
    let w = u32::try_from(dims.width.0).ok()?;
    let h = u32::try_from(dims.height.0).ok()?;
    let bgra = decoded.as_bytes(0)?;
    if w == 0 || h == 0 || bgra.len() != (w as usize) * (h as usize) * 4 {
        return None;
    }
    let (r, g, b) = if is_dark {
        (0xF5u8, 0xF5u8, 0xF7u8)
    } else {
        (0x1Cu8, 0x1Cu8, 0x1Eu8)
    };
    let mut rgba = Vec::with_capacity(bgra.len());
    for &[_, _, _, a] in bgra.as_chunks::<4>().0 {
        if a == 0 {
            rgba.extend_from_slice(&[0, 0, 0, 0]);
        } else {
            rgba.extend_from_slice(&[r, g, b, a]);
        }
    }
    let encoded = encode_rgba_png_stored(w, h, &rgba);
    let tinted = Arc::new(Image::from_bytes(ImageFormat::Png, encoded));
    if let Ok(mut guard) = cache.lock() {
        guard.insert((logo, is_dark), Arc::clone(&tinted));
    }
    Some(tinted)
}

/// Renders an official Cloak brand PNG mark matching `ProviderMarks.swift` (`BrandLogoView`).
pub fn brand_logo(logo: BrandLogo, size_px: f32, is_dark: bool) -> AnyElement {
    brand_logo_sized(logo, size_px, size_px, is_dark)
}

/// Renders an official Cloak brand PNG mark with explicit width and height (for wide wordmarks
/// such as `DarkbloomWordmark` and `ThinkingMachines`, matching `BrandLogoView(size:width:)`).
pub fn brand_logo_sized(
    logo: BrandLogo,
    width_px: f32,
    height_px: f32,
    is_dark: bool,
) -> AnyElement {
    let fallback = logo.fallback_icon();
    let fallback_px = width_px.min(height_px);
    let corner = (height_px * 0.22).max(3.0);
    let source: ImageSource = if logo.is_template() {
        ImageSource::Custom(Arc::new(move |window, cx| {
            let Some(img_data) = template_tinted_image(logo, is_dark, cx.svg_renderer()) else {
                return Some(Err(ImageCacheError::Io(Arc::new(std::io::Error::other(
                    "failed to recolor template brand logo",
                )))));
            };
            img_data.use_render_image(window, cx).map(Ok)
        }))
    } else {
        logo.asset_path(is_dark).into()
    };
    let pic = img(source)
        .w(px(width_px))
        .h(px(height_px))
        .flex_shrink_0()
        .object_fit(ObjectFit::Contain)
        .with_fallback(move || lucide_icon(fallback, fallback_px).into_any_element());

    if logo.clips_tile() {
        let mut tile = div()
            .w(px(width_px))
            .h(px(height_px))
            .flex()
            .flex_shrink_0()
            .items_center()
            .justify_center()
            .rounded(px(corner))
            .overflow_hidden()
            .child(pic);
        if logo.has_light_tile_border() {
            let border = if is_dark {
                rgba(0xFFFFFF2E)
            } else {
                rgba(0x0000001F)
            };
            tile = tile.border_1().border_color(border);
        }
        return tile.into_any_element();
    }

    pic.into_any_element()
}

/// Renders Stable's `ZkApiCircleMark`: circular ring containing the two-facet Ethereum diamond.
pub fn zk_api_circle_mark(size_px: f32, cx: &App) -> AnyElement {
    let fg = cx.theme().foreground;
    let lower_fg = fg.opacity(0.65);
    let ring = (size_px * 0.085).max(1.25);
    let glyph_px = (size_px * 0.62).max(8.0);
    let diamond = canvas(
        |bounds, _, _| bounds,
        move |bounds, _, window, _| {
            let s = bounds.size.width.min(bounds.size.height) / 24.0;
            let ox = bounds.origin.x + (bounds.size.width - s * 24.0) * 0.5;
            let oy = bounds.origin.y + (bounds.size.height - s * 24.0) * 0.5;
            let pt = |x: f32, y: f32| point(ox + s * x, oy + s * y);

            let mut upper = PathBuilder::fill();
            upper.add_polygon(
                &[pt(12.0, 2.2), pt(5.8, 12.3), pt(12.0, 16.0), pt(18.2, 12.3)],
                true,
            );
            if let Ok(path) = upper.build() {
                window.paint_path(path, fg);
            }

            let mut lower = PathBuilder::fill();
            lower.add_polygon(
                &[
                    pt(12.0, 17.5),
                    pt(5.8, 13.8),
                    pt(12.0, 21.8),
                    pt(18.2, 13.8),
                ],
                true,
            );
            if let Ok(path) = lower.build() {
                window.paint_path(path, lower_fg);
            }
        },
    )
    .w(px(glyph_px))
    .h(px(glyph_px))
    .flex_shrink_0();

    div()
        .w(px(size_px))
        .h(px(size_px))
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .rounded_full()
        .border(px(ring))
        .border_color(fg)
        .child(diamond)
        .into_any_element()
}

/// Canonical 13-block pixel-grid coordinates for the Regents Crown mark.
pub const CROWN_13_BLOCKS: &[(usize, usize)] = &[
    (0, 0),
    (2, 0),
    (4, 0),
    (0, 1),
    (1, 1),
    (2, 1),
    (3, 1),
    (4, 1),
    (0, 2),
    (1, 2),
    (2, 2),
    (3, 2),
    (4, 2),
];

/// Renders the bare 13-block Regents Crown mark scaled to fit `size_px` width.
pub fn regents_crown_mark(size_px: f32, color: Hsla) -> Div {
    let block = (size_px / 5.8).max(2.0);
    let pitch = block + (block * 0.2).max(0.8);
    let mut crown = div()
        .relative()
        .w(px(pitch * 4.0 + block))
        .h(px(pitch * 2.0 + block))
        .flex_shrink_0();
    for &(col, row) in CROWN_13_BLOCKS {
        crown = crown.child(
            div()
                .absolute()
                .left(px(col as f32 * pitch))
                .top(px(row as f32 * pitch))
                .w(px(block))
                .h(px(block))
                .rounded(px((block * 0.18).max(0.5)))
                .bg(color),
        );
    }
    crown
}

/// Renders the 13-block Regents Crown mark centered inside a softly tinted rounded tile.
pub fn regents_crown_tile(accent_hex: u32, tile_size: f32) -> Div {
    let color: Hsla = rgb(accent_hex).into();
    div()
        .w(px(tile_size))
        .h(px(tile_size))
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .rounded(px((tile_size * 0.24).round()))
        .bg(rgba((accent_hex << 8) | 0x22))
        .border_1()
        .border_color(rgba((accent_hex << 8) | 0x55))
        .child(regents_crown_mark((tile_size * 0.68).max(11.0), color))
}

/// Renders an Apple System Settings squircle icon matching `RexSquircleIcon` in `SettingsChrome.swift`.
pub fn squircle_icon(icon: LucideIcon, top_rgb: u32, bottom_rgb: u32, size_px: f32) -> Div {
    let radius = (size_px * 0.27).max(4.0);
    let glyph = (size_px * 0.54).max(10.0);
    div()
        .w(px(size_px))
        .h(px(size_px))
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .rounded(px(radius))
        .bg(linear_gradient(
            180.0,
            linear_color_stop(rgb(top_rgb), 0.0),
            linear_color_stop(rgb(bottom_rgb), 1.0),
        ))
        .border_1()
        .border_color(rgba(0xFFFFFF2E))
        .child(lucide_icon(icon, glyph).text_color(rgb(0xFFFFFF)))
}

/// Canonical Cloak Stable `RexSquircleIcon` gradient + Lucide icon specs by Settings tab ID.
pub const fn settings_squircle_spec(tab_id: &str) -> (LucideIcon, u32, u32) {
    match tab_id.as_bytes() {
        b"settings-tab-general" | b"general" => (LucideIcon::Settings, 0x8F8F8F, 0x666666),
        b"settings-tab-remote-hosts" | b"remote_hosts" => (LucideIcon::Globe, 0xAF52DE, 0x5856D6),
        b"settings-tab-interface" | b"interface" => (LucideIcon::AppWindow, 0x3D4252, 0x242633),
        b"settings-tab-themes" | b"themes" => (LucideIcon::Palette, 0xFF2D55, 0x007AFF),
        b"settings-tab-shortcuts" | b"shortcuts" => (LucideIcon::Command, 0x737373, 0x4D4D4D),
        b"settings-tab-notifications" | b"notifications" => (LucideIcon::Bell, 0xFF9500, 0xFF3B30),
        b"settings-tab-status-proofs" | b"status_proofs" => {
            (LucideIcon::ShieldCheck, 0x34C759, 0x30B0C7)
        }
        b"settings-tab-advanced" | b"advanced" => {
            (LucideIcon::SlidersHorizontal, 0x007AFF, 0x5856D6)
        }
        b"settings-tab-developer" | b"developer" => (LucideIcon::Hammer, 0x70859E, 0x4D5C73),
        b"settings-tab-feedback" | b"feedback" => {
            (LucideIcon::MessageSquareWarning, 0x30B0C7, 0x32ADE6)
        }
        _ => (LucideIcon::Settings, 0x8F8F8F, 0x666666),
    }
}

/// Unified brand-artwork & icon namespace consolidating all embedded marks.
pub struct BrandMark;

impl BrandMark {
    pub const CROWN_13_BLOCKS: &'static [(usize, usize)] = CROWN_13_BLOCKS;

    pub fn icon(icon: LucideIcon, size_px: f32) -> Icon {
        lucide_icon(icon, size_px)
    }

    pub fn logo(logo: BrandLogo, size_px: f32, is_dark: bool) -> AnyElement {
        brand_logo(logo, size_px, is_dark)
    }

    pub fn logo_sized(logo: BrandLogo, width_px: f32, height_px: f32, is_dark: bool) -> AnyElement {
        brand_logo_sized(logo, width_px, height_px, is_dark)
    }

    pub fn zk_api_circle(size_px: f32, cx: &App) -> AnyElement {
        zk_api_circle_mark(size_px, cx)
    }

    pub fn crown(size_px: f32, color: Hsla) -> Div {
        regents_crown_mark(size_px, color)
    }

    pub fn crown_tile(accent_hex: u32, tile_size: f32) -> Div {
        regents_crown_tile(accent_hex, tile_size)
    }

    pub fn squircle(icon: LucideIcon, top_rgb: u32, bottom_rgb: u32, size_px: f32) -> Div {
        squircle_icon(icon, top_rgb, bottom_rgb, size_px)
    }

    pub const fn settings_squircle_spec(tab_id: &str) -> (LucideIcon, u32, u32) {
        settings_squircle_spec(tab_id)
    }
}
