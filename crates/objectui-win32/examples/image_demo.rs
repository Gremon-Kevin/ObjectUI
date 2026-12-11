#![windows_subsystem = "windows"]

//! M2.x polychrome-pass verification binary: the renderer now consumes
//! `Scene::polychrome_sprites` (populated by gpui `paint_image` via
//! `PlatformAtlas` during scene building). The example builds a synthetic
//! 256×256 RGBA image in memory (no file I/O, no asset cache), wraps it in
//! an `Arc<RenderImage>`, and hands it to `img(ImageSource::Render(...))`.
//! The polychrome pipeline samples the RGBA8 atlas slot and draws the image
//! at the element bounds.
//!
//! Runtime expectation: a colored gradient square centered on a black
//! background. If the polychrome pass regresses, only the black background
//! shows.

use std::rc::Rc;
use std::sync::Arc;

use image::{Frame, ImageBuffer, Rgba};
use smallvec::SmallVec;

use objectui_core as gpui;
use gpui::{
    App, AppContext, Application, ImageSource, IntoElement, ParentElement, Render, Styled,
    Window, WindowOptions, black, div, img, px,
};
use objectui_win32::Win32Platform;

struct ImageView {
    image: Arc<gpui::RenderImage>,
}

impl Render for ImageView {
    fn render(&mut self, _window: &mut Window, _cx: &mut gpui::Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .bg(black())
            .child(
                div()
                    .absolute()
                    .top(px(80.))
                    .left(px(80.))
                    .size(px(256.))
                    .child(img(ImageSource::Render(self.image.clone()))),
            )
    }
}

/// Build a 256×256 RGBA image: a simple 2-stop diagonal gradient (red → blue)
/// with a solid alpha channel. Bytes are laid out as `[R, G, B, A]` per pixel,
/// which the polychrome shader samples directly from an `R8G8B8A8_UNORM`
/// atlas (no BGRA swap on the Vulkan path, unlike gpui's Metal backend).
fn make_gradient_image() -> Arc<gpui::RenderImage> {
    let (w, h) = (256u32, 256u32);
    let mut buf: ImageBuffer<Rgba<u8>, Vec<u8>> = ImageBuffer::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let t = (x + y) as f32 / (w + h - 2) as f32;
            let r = (255.0 * t) as u8;
            let b = (255.0 * (1.0 - t)) as u8;
            buf.put_pixel(x, y, Rgba([r, 0, b, 255]));
        }
    }
    let frame = Frame::new(buf);
    Arc::new(gpui::RenderImage::new(SmallVec::from_elem(frame, 1)))
}

fn main() {
    let platform = Win32Platform::new().expect("init win32 platform");
    let image = make_gradient_image();
    Application::with_platform(Rc::new(platform)).run(|app: &mut App| {
        app.open_window(WindowOptions::default(), |_window, cx| {
            cx.new(|_| ImageView { image })
        })
        .expect("open window");
    });
}
