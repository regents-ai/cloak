//! Embedded asset bundle (`CloakAssets`: Lucide SVGs and official brand PNGs)
//! and shared brand marks, 13-block Regents Crown, Ethereum zkAPI circle, and Settings squircles.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use gpui_kit::assets::AllAssets;
pub use gpui_kit::assets::IconName as LucideIcon;
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::tokens::{paint_poly, safe_px};

const PLAIN: u8 = 0;
const TILE: u8 = 1;
const TILE_BORDER: u8 = 3;
const TEMPLATE: u8 = 4;

macro_rules! define_brand_logos {
    (@asset $file:literal) => {
        (concat!("logos/", $file),
         include_bytes!(concat!("../../../packaging/assets/logos/", $file))
             .as_slice())
    };
    (single: [ $($s_var:ident => $s_file:literal, $s_flags:ident);* $(;)? ],
     extra: [ $($e_var:ident => $e_file:literal, $e_path:literal, $e_flags:ident);* $(;)? ],
     themed: [ $($t_var:ident => ($t_dark:literal, $t_light:literal), $t_flags:ident);* $(;)? ],) => {
        const BRAND_LOGO_ASSETS: &[(&str, &[u8])] = &[
            $( define_brand_logos!(@asset $s_file), )*
            $( (concat!("logos/", $e_file), include_bytes!($e_path).as_slice()), )*
            $( define_brand_logos!(@asset $t_dark), define_brand_logos!(@asset $t_light), )*
        ];

        /// Official bundled brand artwork matching Cloak Stable `ProviderMarks.swift`.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum BrandLogo { $( $s_var, )* $( $e_var, )* $( $t_var, )* }

        impl BrandLogo {
            pub const fn asset_path(self, is_dark: bool) -> &'static str {
                match self {
                    $( Self::$s_var => concat!("logos/", $s_file), )*
                    $( Self::$e_var => concat!("logos/", $e_file), )*
                    $( Self::$t_var if is_dark => concat!("logos/", $t_dark),
                       Self::$t_var => concat!("logos/", $t_light), )*
                }
            }
            const fn flags(self) -> u8 {
                match self {
                    $( Self::$s_var => $s_flags, )*
                    $( Self::$e_var => $e_flags, )*
                    $( Self::$t_var => $t_flags, )*
                }
            }
        }
    };
}

define_brand_logos! {
    single: [
        Near => "near.png", TILE;
        Phala => "phala.png", TILE;
        Boundless => "boundless.png", TEMPLATE;
        Venice => "venice.png", TILE_BORDER;
        Chutes => "chutes.png", TEMPLATE;
        Orbio => "orbio.png", PLAIN;
        Prime => "prime.png", TEMPLATE;
        Pearl => "pearl.png", TEMPLATE;
        Engy => "engy.png", PLAIN;
        DeepInfra => "deepinfra.png", PLAIN;
        AkashMl => "akashml.png", TEMPLATE;
        Malibu => "malibu.png", TILE;
        Darkbloom => "darkbloom.png", PLAIN;
        DarkbloomWordmark => "darkbloom-wordmark.png", TEMPLATE;
        Antseed => "antseed.png", TEMPLATE;
        Taskmarket => "taskmarket.png", TILE;
        Poidh => "poidh.png", TILE;
        Arkhai => "arkhai.png", TEMPLATE;
        Yukon => "yukon.png", TILE;
        Bio => "bio.png", TILE;
        Molecule => "molecule.png", TEMPLATE;
        Imd => "imd.png", TILE_BORDER;
        PrivacyPools => "privacy-pools.png", TEMPLATE;
        Railgun => "railgun.png", PLAIN;
        Zcash => "zcash.png", PLAIN;
        Aztec => "aztec.png", PLAIN;
        Techtree => "techtree.png", TILE;
        Tempo => "tempo.png", TEMPLATE;
        Base => "base.png", TEMPLATE;
        Qwen => "qwen.png", TEMPLATE;
        ThinkingMachines => "thinking-machines.png", TEMPLATE;
        Tacit => "tacit.png", PLAIN;
        Seal => "seal.png", PLAIN;
    ],
    extra: [
        Surplus => "surplus.png", "../assets/surplus.png", PLAIN;
        Blackthorn => "blackthorn.png", "../assets/blackthorn.png", TILE;
        Dolphin => "dolphin.png", "../../../packaging/assets/logos/dolphin.png", TILE;
        Fireworks => "fireworks.png", "../../../packaging/assets/logos/fireworks.png", TILE_BORDER;
        Lutheos => "lutheos.png", "../../../packaging/assets/logos/lutheos.png", TILE_BORDER;
        Fluence => "fluence.png", "../../../packaging/assets/logos/fluence.png", TILE_BORDER;
        OffRouter => "offrouter.png", "../../../packaging/assets/logos/offrouter.png", TILE_BORDER;
        Morph => "morph.png", "../../../packaging/assets/logos/morph.png", TILE_BORDER;
        Visa => "visa.png", "../assets/visa.png", TEMPLATE;
        TempoWordmark => "tempo-wordmark.png", "../../../packaging/assets/logos/tempo-wordmark.png", TEMPLATE;
    ],
    themed: [
        OpenGradient => ("opengradient-dark.png", "opengradient-light.png"), PLAIN;
        OpenRouter => ("openrouter-dark.png", "openrouter-light.png"), PLAIN;
    ],
}

impl BrandLogo {
    pub const fn clips_tile(self) -> bool {
        self.flags() & TILE != 0
    }

    pub const fn has_light_tile_border(self) -> bool {
        self.flags() & 2 != 0
    }

    pub const fn is_template(self) -> bool {
        self.flags() & TEMPLATE != 0
    }

    pub const fn fallback_icon(self) -> LucideIcon {
        use LucideIcon as I;
        match self {
            Self::Darkbloom | Self::DarkbloomWordmark => I::Zap,
            Self::Antseed => I::Globe,
            Self::Blackthorn | Self::Dolphin | Self::Malibu => I::Cpu,
            Self::Taskmarket => I::Briefcase,
            Self::Visa => I::CreditCard,
            Self::Poidh => I::CircleCheck,
            Self::Arkhai => I::Server,
            Self::Yukon => I::Compass,
            Self::Bio | Self::Molecule => I::Atom,
            Self::Imd | Self::Techtree => I::Network,
            Self::PrivacyPools | Self::Railgun | Self::Aztec | Self::Tacit | Self::Seal => {
                I::Shield
            }
            Self::Zcash | Self::OpenGradient => I::ShieldCheck,
            Self::Pearl
            | Self::Fireworks
            | Self::Lutheos
            | Self::Morph
            | Self::Fluence
            | Self::OffRouter => I::Sparkles,
            _ => I::LayoutGrid,
        }
    }
}

/// Composite GPUI `AssetSource` serving embedded brand PNGs at `logos/<name>.png`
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

fn push_png_chunk(out: &mut Vec<u8>, tag: &[u8; 4], payload: &[u8]) {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in tag.iter().chain(payload) {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xEDB8_8320 & (crc & 1).wrapping_neg());
        }
    }
    out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    out.extend_from_slice(tag);
    out.extend_from_slice(payload);
    out.extend_from_slice(&(!crc).to_be_bytes());
}

fn encode_rgba_png_stored(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    let row_bytes = (width as usize) * 4;
    let mut scan = Vec::with_capacity((height as usize) * (row_bytes + 1));
    for row in rgba.chunks_exact(row_bytes) {
        scan.push(0);
        scan.extend_from_slice(row);
    }
    let chunks = scan.len().div_ceil(65_535).max(1);
    let mut zlib = Vec::with_capacity(6 + scan.len() + chunks * 5);
    zlib.extend_from_slice(&[0x78, 0x01]);
    for (idx, chunk) in scan.chunks(65_535).enumerate() {
        let len = chunk.len() as u16;
        zlib.push(u8::from(idx + 1 == chunks));
        zlib.extend_from_slice(&len.to_le_bytes());
        zlib.extend_from_slice(&(!len).to_le_bytes());
        zlib.extend_from_slice(chunk);
    }
    let (mut s1, mut s2) = (1u32, 0u32);
    for &b in &scan {
        s1 = (s1 + u32::from(b)) % 65_521;
        s2 = (s2 + s1) % 65_521;
    }
    zlib.extend_from_slice(&((s2 << 16) | s1).to_be_bytes());
    let mut ihdr = [0u8; 13];
    ihdr[0..4].copy_from_slice(&width.to_be_bytes());
    ihdr[4..8].copy_from_slice(&height.to_be_bytes());
    ihdr[8..10].copy_from_slice(&[8, 6]);
    let mut png = Vec::with_capacity(57 + zlib.len());
    png.extend_from_slice(b"\x89PNG\r\n\x1A\n");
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
    let cache = CACHE.get_or_init(Default::default);
    let lock = || cache.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(hit) = lock().get(&(logo, is_dark)) {
        return Some(Arc::clone(hit));
    }
    let (_, raw) = BRAND_LOGO_ASSETS
        .iter()
        .find(|(p, _)| *p == logo.asset_path(is_dark))?;
    let decoded = Image::from_bytes(ImageFormat::Png, raw.to_vec())
        .to_image_data(svg_renderer)
        .ok()?;
    let dims = decoded.size(0);
    let (w, h) = (
        u32::try_from(dims.width.0).ok()?,
        u32::try_from(dims.height.0).ok()?,
    );
    let bgra = decoded.as_bytes(0)?;
    if w == 0 || h == 0 || bgra.len() != (w as usize) * (h as usize) * 4 {
        return None;
    }
    let ink = if is_dark {
        [0xF5, 0xF5, 0xF7]
    } else {
        [0x1C, 0x1C, 0x1E]
    };
    let px_of = |&[_, _, _, a]: &[u8; 4]| {
        if a == 0 {
            [0; 4]
        } else {
            [ink[0], ink[1], ink[2], a]
        }
    };
    let rgba: Vec<u8> = bgra.as_chunks::<4>().0.iter().flat_map(px_of).collect();
    let png = encode_rgba_png_stored(w, h, &rgba);
    let tinted = Arc::new(Image::from_bytes(ImageFormat::Png, png));
    lock().insert((logo, is_dark), Arc::clone(&tinted));
    Some(tinted)
}

fn centered_box(w: f32, h: f32) -> Div {
    div()
        .w(px(w))
        .h(px(h))
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
}

/// Unified brand-artwork & icon namespace consolidating all embedded marks.
pub struct BrandMark;

impl BrandMark {
    pub const CROWN_13_BLOCKS: &'static [(usize, usize)] = &[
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

    pub fn icon(icon: LucideIcon, size_px: f32) -> Icon {
        Icon::new(icon)
            .size(px(safe_px(size_px, 14.0)))
            .flex_shrink_0()
    }

    pub fn logo(logo: BrandLogo, size_px: f32, is_dark: bool) -> AnyElement {
        Self::logo_sized(logo, size_px, size_px, is_dark)
    }

    pub fn logo_sized(logo: BrandLogo, width_px: f32, height_px: f32, is_dark: bool) -> AnyElement {
        let (w, h) = (safe_px(width_px, 16.0), safe_px(height_px, 16.0));
        let (fallback, fallback_px) = (logo.fallback_icon(), w.min(h));
        let source: ImageSource = if logo.is_template() {
            ImageSource::Custom(Arc::new(move |window, cx| {
                let Some(img_data) = template_tinted_image(logo, is_dark, cx.svg_renderer()) else {
                    let err = std::io::Error::other("failed to recolor template brand logo");
                    return Some(Err(ImageCacheError::Io(Arc::new(err))));
                };
                img_data.use_render_image(window, cx).map(Ok)
            }))
        } else {
            logo.asset_path(is_dark).into()
        };
        let pic = img(source)
            .w(px(w))
            .h(px(h))
            .flex_shrink_0()
            .object_fit(ObjectFit::Contain)
            .with_fallback(move || Self::icon(fallback, fallback_px).into_any_element());
        if !logo.clips_tile() {
            return pic.into_any_element();
        }
        centered_box(w, h)
            .rounded(px((h * 0.22).max(3.0)))
            .overflow_hidden()
            .when(logo.has_light_tile_border(), |t| {
                t.border_1()
                    .border_color(rgba(if is_dark { 0xFFFFFF2E } else { 0x0000001F }))
            })
            .child(pic)
            .into_any_element()
    }

    pub fn zk_api_circle(size_px: f32, cx: &App) -> AnyElement {
        let size_px = safe_px(size_px, 18.0);
        let fg = cx.theme().foreground;
        let glyph = (size_px * 0.62).max(8.0);
        let diamond = canvas(
            |b, _, _| b,
            move |b, _, w, _| {
                let s = b.size.width.min(b.size.height) / 24.0;
                if !f32::from(s).is_finite() || f32::from(s) <= 0.0 {
                    return;
                }
                let ox = b.origin.x + (b.size.width - s * 24.0) * 0.5;
                let oy = b.origin.y + (b.size.height - s * 24.0) * 0.5;
                let pt = |x: f32, y: f32| point(ox + s * x, oy + s * y);
                let top = [pt(12., 2.2), pt(5.8, 12.3), pt(12., 16.), pt(18.2, 12.3)];
                let bot = [pt(12., 17.5), pt(5.8, 13.8), pt(12., 21.8), pt(18.2, 13.8)];
                paint_poly(w, &top, fg);
                paint_poly(w, &bot, fg.opacity(0.65));
            },
        )
        .size(px(glyph))
        .flex_shrink_0();
        centered_box(size_px, size_px)
            .rounded_full()
            .border(px((size_px * 0.085).max(1.25)))
            .border_color(fg)
            .child(diamond)
            .into_any_element()
    }

    pub fn crown(size_px: f32, color: Hsla) -> Div {
        Self::blocks(Self::CROWN_13_BLOCKS, 3, size_px, color)
    }

    /// The thirteen blocks of the crown on a 5×5 grid, numbered left to right.
    pub fn product_mark(cells: [usize; 13], size_px: f32, color: Hsla) -> Div {
        Self::blocks(&cells.map(|i| (i % 5, i / 5)), 5, size_px, color)
    }

    /// Spine uses a sixth row for the fine point at the lower left.
    pub fn quill(color: Hsla) -> Div {
        const SPINE: [usize; 13] = [4, 9, 10, 11, 14, 15, 16, 19, 20, 21, 25, 26, 30];
        // Keep the existing 19-point alignment in Customize Sidebar.
        centered_box(19., 19.).child(Self::block_grid(
            &SPINE.map(|i| (i % 6, i / 6)),
            [6, 6],
            2.,
            3.,
            color,
        ))
    }

    fn blocks(cells: &[(usize, usize)], rows: u8, size_px: f32, color: Hsla) -> Div {
        let block = (safe_px(size_px, 16.0) / 5.8).max(2.0);
        let pitch = block + (block * 0.2).max(0.8);
        Self::block_grid(cells, [5, rows], block, pitch, color)
    }

    fn block_grid(
        cells: &[(usize, usize)],
        [columns, rows]: [u8; 2],
        block: f32,
        pitch: f32,
        color: Hsla,
    ) -> Div {
        let radius = px((block * 0.18).max(0.5));
        div()
            .relative()
            .w(px(pitch * f32::from(columns - 1) + block))
            .h(px(pitch * f32::from(rows - 1) + block))
            .flex_shrink_0()
            .children(cells.iter().map(|&(c, r)| {
                div()
                    .absolute()
                    .left(px(c as f32 * pitch))
                    .top(px(r as f32 * pitch))
                    .size(px(block))
                    .rounded(radius)
                    .bg(color)
            }))
    }

    pub fn crown_tile(accent_hex: u32, tile_size: f32) -> Div {
        let size = safe_px(tile_size, 24.0);
        centered_box(size, size)
            .rounded(px((size * 0.24).round()))
            .bg(rgba((accent_hex << 8) | 0x22))
            .border_1()
            .border_color(rgba((accent_hex << 8) | 0x55))
            .child(Self::crown((size * 0.68).max(11.0), rgb(accent_hex).into()))
    }

    pub fn squircle(icon: LucideIcon, top_rgb: u32, bottom_rgb: u32, size_px: f32) -> Div {
        let size = safe_px(size_px, 24.0);
        let grad = linear_gradient(
            180.0,
            linear_color_stop(rgb(top_rgb), 0.0),
            linear_color_stop(rgb(bottom_rgb), 1.0),
        );
        centered_box(size, size)
            .rounded(px((size * 0.27).max(4.0)))
            .bg(grad)
            .border_1()
            .border_color(rgba(0xFFFFFF2E))
            .child(Self::icon(icon, (size * 0.54).max(10.0)).text_color(rgb(0xFFFFFF)))
    }

    pub const fn settings_squircle_spec(tab_id: &str) -> (LucideIcon, u32, u32) {
        use LucideIcon as I;
        match tab_id.as_bytes() {
            b"settings-tab-remote-hosts" | b"remote_hosts" => (I::Globe, 0xAF52DE, 0x5856D6),
            b"settings-tab-interface" | b"interface" => (I::AppWindow, 0x3D4252, 0x242633),
            b"settings-tab-themes" | b"themes" => (I::Palette, 0xFF2D55, 0x007AFF),
            b"settings-tab-shortcuts" | b"shortcuts" => (I::Command, 0x737373, 0x4D4D4D),
            b"settings-tab-notifications" | b"notifications" => (I::Bell, 0xFF9500, 0xFF3B30),
            b"settings-tab-status-proofs" | b"status_proofs" => {
                (I::ShieldCheck, 0x34C759, 0x30B0C7)
            }
            b"settings-tab-advanced" | b"advanced" => (I::SlidersHorizontal, 0x007AFF, 0x5856D6),
            b"settings-tab-developer" | b"developer" => (I::Hammer, 0x70859E, 0x4D5C73),
            b"settings-tab-feedback" | b"feedback" => (I::MessageSquareWarning, 0x30B0C7, 0x32ADE6),
            _ => (I::Settings, 0x8F8F8F, 0x666666),
        }
    }
}
