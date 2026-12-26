//! Sample Cloak's bundled artwork once per visible mark and theme.
//! Extract the ink independently of the brand tile and the current background.

use image::{GrayImage, Luma};
use std::sync::Arc;

use crate::{BrandLogo, BrandMark, CloakAssets, LucideIcon, ThemeTokens};
use gpui_kit::*;

#[derive(Clone, Copy)]
pub(super) enum Mark {
    Brand(BrandLogo),
    Symbol(LucideIcon),
    Vector(&'static str),
    Product([usize; 13]),
    Crown,
}

// Same geometry as the native Gray and zkAPI marks, without a cloak-core dependency.
pub(super) const GRAY: &str = concat!(
    r#"<svg xmlns="http://www.w3.org/2000/svg" width="108" height="108" viewBox="36 36 108 108"><path d=""#,
    "M40 40H46.25V140H40V40ZM58.75 40H65V140H58.75V40Z",
    "M77.5 40H83.75V140H73.3333V73.3333H77.5V40Z",
    "M96.25 40H102.5V140H92.0833V73.3333H96.25V40Z",
    "M115 40H121.25V106.667H129.583V73.3333H133.75V40H140V140H106.667V106.667H110.833V73.3333H115V40Z",
    r#""/></svg>"#
);
pub(super) const ETH: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24">
<path d="M12 2L5.8 12.3 12 16 18.2 12.3Z M12 17.5L5.8 13.8 12 21.8 18.2 13.8Z"/></svg>"#;
pub(super) const ZK: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="36" height="36" viewBox="-6 -6 36 36">
<circle cx="12" cy="12" r="16" stroke="black" stroke-width="3" fill="none"/>
<path d="M12 2L5.8 12.3 12 16 18.2 12.3Z M12 17.5L5.8 13.8 12 21.8 18.2 13.8Z"/></svg>"#;

impl Mark {
    pub(super) fn original(self, dark: bool, color: Rgba, cx: &App) -> AnyElement {
        let art = self.art(110., dark, color, cx);
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(color.opacity(0.07))
            .child(art)
            .into_any_element()
    }

    pub(super) fn art(self, size: f32, dark: bool, color: Rgba, cx: &App) -> AnyElement {
        use BrandLogo::*;
        let fg = ThemeTokens::of(cx).fg;
        match self {
            Self::Brand(logo) => match logo {
                Darkbloom if size > 32. => {
                    BrandMark::logo_sized(DarkbloomWordmark, 164., 54., dark)
                }
                Tempo if size > 32. => BrandMark::logo_sized(TempoWordmark, 164., 54., dark),
                Visa | ThinkingMachines if size > 32. => {
                    BrandMark::logo_sized(logo, 164., 90., dark)
                }
                _ => BrandMark::logo(logo, size, dark),
            },
            Self::Symbol(icon) => BrandMark::icon(icon, size * 0.91)
                .text_color(fg)
                .into_any_element(),
            Self::Vector(svg_data) => svg()
                .data(svg_data.as_bytes())
                .size(px(size))
                .text_color(fg)
                .into_any_element(),
            Self::Product(cells) => {
                BrandMark::product_mark(cells, size, color.into()).into_any_element()
            }
            Self::Crown => BrandMark::crown(size, color.into()).into_any_element(),
        }
    }

    fn image(self, dark: bool, cx: &App) -> Option<Arc<RenderImage>> {
        let svg = cx.svg_renderer();
        match self {
            Self::Brand(logo) => {
                let bytes = CloakAssets.load(logo.asset_path(dark)).ok()??;
                Image::from_bytes(ImageFormat::Png, bytes.into_owned())
                    .to_image_data(svg)
                    .ok()
            }
            Self::Symbol(icon) => {
                let bytes = CloakAssets.load(&icon.path()).ok()??;
                svg.render_single_frame(&bytes, 6.).ok()
            }
            Self::Vector(data) => svg.render_single_frame(data.as_bytes(), 4.).ok(),
            Self::Product(_) | Self::Crown => None,
        }
    }

    pub(super) fn mask(self, dark: bool, cx: &App) -> GrayImage {
        if let Some(image) = self.image(dark, cx)
            && let Some(bytes) = image.as_bytes(0)
        {
            let size = image.size(0);
            let width = size.width.0 as u32;
            let height = size.height.0 as u32;
            let mut ink = GrayImage::new(width, height);
            let (mut left, mut top, mut right, mut bottom) = (width, height, 0, 0);
            for ((x, y, pixel), rgba) in ink.enumerate_pixels_mut().zip(bytes.as_chunks::<4>().0) {
                let weight = self.coverage(*rgba);
                *pixel = Luma([(255. * weight) as u8]);
                if weight > 0.14 {
                    left = left.min(x);
                    top = top.min(y);
                    right = right.max(x + 1);
                    bottom = bottom.max(y + 1);
                }
            }
            if right > left && bottom > top {
                return image::imageops::crop_imm(&ink, left, top, right - left, bottom - top)
                    .to_image();
            }
        }
        let cells = match self {
            Self::Product(cells) => cells,
            Self::Crown => std::array::from_fn(|i| {
                let (x, y) = BrandMark::CROWN_13_BLOCKS[i];
                x + (y + 1) * 5
            }),
            _ => return GrayImage::new(1, 1),
        };
        GrayImage::from_fn(34, 34, |x, y| {
            let lit = x % 7 < 6 && y % 7 < 6 && cells.contains(&((x / 7 + 5 * (y / 7)) as usize));
            Luma([if lit { 255 } else { 0 }])
        })
    }

    // Some brands ship on a solid tile. Isolate the foreground channel from
    // those tiles instead of treating the entire opaque square as a logo.
    fn coverage(self, [_, g, r, a]: [u8; 4]) -> f32 {
        use BrandLogo::*;
        let (g, r) = (g as f32 / 255., r as f32 / 255.);
        let ink = match self {
            Self::Brand(Near | Malibu | Bio | Yukon) => (r - 0.15) * 1.3,
            Self::Brand(Blackthorn | Dolphin) => (g - 0.53) * 2.25,
            Self::Brand(Phala | Techtree) => (0.65 - g) * 2.,
            Self::Brand(Morph) => (g - 0.10) * 1.6,
            Self::Brand(Venice | Imd | Lutheos | Fluence) => 1. - r,
            Self::Brand(Fireworks) => (0.97 - r) * 1.25,
            // Keep the shaded left pane above the animated contour's halfway cutoff.
            Self::Brand(OffRouter) => (g - 0.02) * 8.,
            Self::Brand(Poidh) => (r - 0.40) * 1.9,
            Self::Brand(Taskmarket) => (g - 0.25) * 1.55,
            Self::Brand(Railgun) => (g - 0.10) * 1.65,
            Self::Brand(Orbio | Seal | Zcash) => 0.18 + 0.82 * g,
            _ => 1.,
        };
        ink.clamp(0., 1.) * a as f32 / 255.
    }
}
