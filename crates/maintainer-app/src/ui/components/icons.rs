//! Cached monochrome 16px line icons and the system-status dot.

use std::sync::OnceLock;

use iced::widget::{Space, container, svg};
use iced::{Background, Border, Color, Element};

use crate::state::Page;

macro_rules! glyph {
    ($path:literal) => {
        concat!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.75" stroke-linecap="round" stroke-linejoin="round">"#, $path, "</svg>").as_bytes()
    };
}

macro_rules! icons {
    ($($name:ident => $data:expr),+ $(,)?) => {
        #[derive(Clone, Copy)]
        pub enum Icon { $($name),+ }
        const ICONS: &[&[u8]] = &[$($data),+];
    };
}

icons! {
    Home => glyph!(r#"<path d="M3 10.5 12 3l9 7.5M5 9.5V20h5v-6h4v6h5V9.5"/>"#),
    Activity => glyph!(r#"<path d="M2 12h5l3-7 4 14 3-7h5"/>"#),
    Drive => glyph!(r#"<rect x="3" y="5" width="18" height="14" rx="3"/><path d="M3 13h18m-14 3h.01m4 0h.01"/>"#),
    Updates => glyph!(r#"<path d="M12 3v11m-4-4 4 4 4-4M4 16v3a1 1 0 0 0 1 1h14a1 1 0 0 0 1-1v-3"/>"#),
    Health => glyph!(r#"<path d="M12 21s-7-4.5-9-9.5A5.2 5.2 0 0 1 12 6a5.2 5.2 0 0 1 9 5.5C19 16.5 12 21 12 21z"/>"#),
    Settings => glyph!(r#"<circle cx="12" cy="12" r="3"/><path d="m10 3-.7 2.2-2 .9-2.1-.9-2 3.5L5 10.3v2.4l-1.8 1.6 2 3.5 2.1-.8 2 .9.7 2.1h4l.7-2.1 2-.9 2.1.8 2-3.5-1.8-1.6v-2.4l1.8-1.6-2-3.5-2.1.9-2-.9L14 3z"/>"#),
    Cpu => glyph!(r#"<rect x="6" y="6" width="12" height="12" rx="2"/><path d="M9 3v3m6-3v3M9 18v3m6-3v3M3 9h3m-3 6h3m12-6h3m-3 6h3"/><rect x="9.5" y="9.5" width="5" height="5" rx="1"/>"#),
    Memory => glyph!(r#"<rect x="3" y="6" width="18" height="11" rx="2"/><path d="M7 10v3m5-3v3m5-3v3M6 17v3m4-3v3m4-3v3m4-3v3"/>"#),
    Network => glyph!(r#"<path d="M3 9a14 14 0 0 1 18 0M6 12.5a9 9 0 0 1 12 0m-9 3.5a4.5 4.5 0 0 1 6 0m-3 3.5h.01"/>"#),
    Attention => glyph!(r#"<path d="M10.4 4.6 3 18a1.5 1.5 0 0 0 1.3 2.2h15.4A1.5 1.5 0 0 0 21 18L13.6 4.6a1.8 1.8 0 0 0-3.2 0ZM12 9v4m0 3.5h.01"/>"#),
    Arrow => glyph!(r#"<path d="M4 12h15m-6-6 6 6-6 6"/>"#),
}

pub fn app_icon<'a, M: 'a>() -> Element<'a, M> {
    static HANDLE: OnceLock<svg::Handle> = OnceLock::new();
    let handle = HANDLE.get_or_init(|| {
        svg::Handle::from_memory(include_bytes!(
            "../../../../../data/icons/hicolor/scalable/apps/io.github.maintainerapp.Maintainer.svg"
        ).as_slice())
    });
    svg(handle.clone()).width(32).height(32).into()
}

pub fn icon<'a, M: 'a>(glyph: Icon, color: Color) -> Element<'a, M> {
    sized_icon(glyph, color, 16)
}

fn sized_icon<'a, M: 'a>(glyph: Icon, color: Color, size: u16) -> Element<'a, M> {
    static HANDLES: OnceLock<Vec<svg::Handle>> = OnceLock::new();
    let handles = HANDLES.get_or_init(|| {
        ICONS
            .iter()
            .map(|bytes| svg::Handle::from_memory(*bytes))
            .collect()
    });
    svg(handles[glyph as usize].clone())
        .width(size)
        .height(size)
        .style(move |_, _| svg::Style { color: Some(color) })
        .into()
}

pub fn page_icon<'a, M: 'a>(page: Page, color: Color) -> Element<'a, M> {
    let glyph = match page {
        Page::Home => Icon::Home,
        Page::Activity => Icon::Activity,
        Page::Storage => Icon::Drive,
        Page::Updates => Icon::Updates,
        Page::Health => Icon::Health,
        Page::Settings => Icon::Settings,
    };
    sized_icon(glyph, color, 18)
}

pub fn status_dot<'a, M: 'a>(color: Color) -> Element<'a, M> {
    container(Space::new(8, 8))
        .style(move |_| container::Style {
            background: Some(Background::Color(color)),
            border: Border::default().rounded(4),
            ..Default::default()
        })
        .into()
}
