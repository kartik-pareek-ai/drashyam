//! Terminal cover-art rendering via `ratatui-image`.
//!
//! Uses the `StatefulImage`/`StatefulProtocol` API so resize+encode work only
//! happens when the render area changes. Protocol is auto-detected once at
//! startup (Kitty / Sixel / iTerm2 where supported), falling back to Unicode
//! half-block TrueColor — which works on Windows Terminal, WezTerm, Ghostty,
//! and classic terminals alike.

use ratatui::layout::Rect;
use ratatui_image::picker::Picker;
use ratatui_image::protocol::StatefulProtocol;
use ratatui_image::{Resize, ResizeEncodeRender, StatefulImage};

/// Build the picker once (queries the terminal for graphics capabilities).
/// Falls back to half-blocks with a guessed font size.
pub fn make_picker() -> Picker {
    Picker::from_query_stdio().unwrap_or_else(|_| Picker::from_fontsize((10, 20)))
}

/// Create a stateful protocol for an image.
pub fn new_protocol(picker: &Picker, img: &image::DynamicImage) -> StatefulProtocol {
    picker.new_resize_protocol(img.clone())
}

/// Render a stateful protocol into `area`, re-encoding only on area changes.
pub fn render(frame: &mut ratatui::Frame, proto: &mut StatefulProtocol, area: Rect) {
    if area.width < 2 || area.height < 2 {
        return;
    }
    let resize = Resize::Fit(None);
    if proto.needs_resize(&resize, area).is_some() {
        proto.resize_encode(&resize, area);
    }
    frame.render_stateful_widget(StatefulImage::default().resize(resize), area, proto);
}
