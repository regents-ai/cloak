//! Strictly file-disjoint Cloak desktop sphere renderers (`WP-0C` / Wave 2 ready).

pub mod apps;
pub mod chat;
pub mod cloud;
pub mod help;
pub mod local;
pub mod private_funds;
pub mod regents;
pub mod settings;
pub mod work;

// A preview never fetches document images or decodes document-provided data URLs.
fn offline_markdown(
    id: impl Into<gpui_kit::ElementId>,
    text: impl Into<gpui_kit::SharedString>,
) -> gpui_kit::component::text::TextView {
    use gpui_kit::component::text::{MarkdownExtensions, TextView};

    TextView::markdown(id, text)
        .markdown_extensions(MarkdownExtensions::default().raw_html(false))
        .image_source(|_| "icons/image-off.svg".into())
        .selectable(true)
}
