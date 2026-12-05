//! The terminal wallpaper: an app-wide global holding the picture from the
//! settings, decoded, downscaled and blurred on a background thread and
//! shared by every tab. The tint over it is drawn by the views.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use gpui::{App, Global, ImageSource, ObjectFit, RenderImage, Task, div, img, prelude::*};
use image::{Frame, RgbaImage, imageops::FilterType};

use crate::settings::Settings;

/// Longest edge kept after decoding: larger pictures only cost memory.
const MAX_EDGE: u32 = 2560;
/// Settings that change quickly (blur slider drags) settle this long before
/// the picture is reprocessed.
const DEBOUNCE: Duration = Duration::from_millis(60);

#[derive(Default)]
pub struct Wallpaper {
    /// Picture and blur the current (or pending) image is for.
    wanted: Option<(PathBuf, u8)>,
    image: Option<Arc<RenderImage>>,
    /// Decoded, unblurred picture, reused when only the blur changes.
    source: Option<(PathBuf, Arc<RgbaImage>)>,
    error: Option<String>,
    _task: Option<Task<()>>,
}

impl Global for Wallpaper {}

impl Wallpaper {
    pub fn init(cx: &mut App) {
        cx.set_global(Self::default());
        sync(cx);
        cx.observe_global::<Settings>(sync).detach();
    }

    /// The picture to draw, once loaded.
    pub fn image(cx: &App) -> Option<Arc<RenderImage>> {
        cx.global::<Self>().image.clone()
    }

    /// Why the picture from the settings could not be shown.
    pub fn error(cx: &App) -> Option<String> {
        cx.global::<Self>().error.clone()
    }
}

/// The picture scaled to cover its parent (which must be `relative`).
/// GPUI paints a cover-fit image past its element's bounds when the aspect
/// ratios differ, so it is clipped here; otherwise it spills over the tab
/// strip in wide (maximized) windows.
pub fn cover(image: Arc<RenderImage>) -> impl IntoElement {
    div().absolute().inset_0().overflow_hidden().child(
        img(ImageSource::Render(image))
            .size_full()
            .object_fit(ObjectFit::Cover),
    )
}

/// Start loading when the picture or its blur changed in the settings.
fn sync(cx: &mut App) {
    let s = Settings::get(cx);
    let wanted = s.background_image.clone().map(|p| (p, s.background_blur));
    if cx.global::<Wallpaper>().wanted == wanted {
        return;
    }
    let Some((path, blur)) = wanted.clone() else {
        let old = cx.update_global(|w: &mut Wallpaper, _| {
            w.wanted = None;
            w.source = None;
            w.error = None;
            w._task = None;
            w.image.take()
        });
        if let Some(old) = old {
            cx.drop_image(old, None);
        }
        return;
    };

    let source = cx
        .global::<Wallpaper>()
        .source
        .as_ref()
        .filter(|(p, _)| *p == path)
        .map(|(_, img)| img.clone());
    let task = cx.spawn(async move |cx| {
        cx.background_executor().timer(DEBOUNCE).await;
        let job_path = path.clone();
        let result = cx
            .background_executor()
            .spawn(async move {
                let source = match source {
                    Some(s) => s,
                    None => Arc::new(decode(&job_path)?),
                };
                let image = render(&source, blur);
                anyhow::Ok((source, image))
            })
            .await;
        let _ = cx.update(|cx| {
            let old = cx.update_global(|w: &mut Wallpaper, _| {
                if w.wanted.as_ref() != Some(&(path.clone(), blur)) {
                    return None; // superseded
                }
                match result {
                    Ok((source, image)) => {
                        w.source = Some((path, source));
                        w.error = None;
                        w.image.replace(Arc::new(image))
                    }
                    Err(e) => {
                        tracing::warn!(path = %path.display(), "cannot load wallpaper: {e:#}");
                        w.source = None;
                        w.error = Some(format!("{e:#}"));
                        w.image.take()
                    }
                }
            });
            if let Some(old) = old {
                cx.drop_image(old, None);
            }
        });
    });
    cx.update_global(|w: &mut Wallpaper, _| {
        // The previous image stays on screen until the new one is ready.
        w.wanted = wanted;
        w._task = Some(task);
    });
}

fn decode(path: &Path) -> anyhow::Result<RgbaImage> {
    let image = image::ImageReader::open(path)?
        .with_guessed_format()?
        .decode()?;
    let image = if image.width() > MAX_EDGE || image.height() > MAX_EDGE {
        image.resize(MAX_EDGE, MAX_EDGE, FilterType::Triangle)
    } else {
        image
    };
    Ok(image.into_rgba8())
}

/// Blur (radius in pixels of a ~1000 px tall picture, so the look does not
/// depend on the file's resolution) and convert to GPUI's BGRA layout.
fn render(source: &RgbaImage, blur: u8) -> RenderImage {
    let mut out = if blur == 0 {
        source.clone()
    } else {
        let scale = (source.height() as f32 / 1000.).max(0.25);
        image::imageops::fast_blur(source, f32::from(blur) * scale)
    };
    for pixel in out.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    RenderImage::new(vec![Frame::new(out)])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn render_swaps_to_bgra_and_blurs() {
        let mut src = RgbaImage::new(8, 8);
        src.put_pixel(0, 0, image::Rgba([10, 20, 30, 255]));
        let plain = render(&src, 0);
        assert_eq!(&plain.as_bytes(0).unwrap()[..4], &[30, 20, 10, 255]);

        src.put_pixel(4, 4, image::Rgba([255, 255, 255, 255]));
        let blurred = render(&src, 4);
        let bytes = blurred.as_bytes(0).unwrap();
        let at = |x: usize, y: usize| bytes[(y * 8 + x) * 4];
        assert!(at(4, 4) < 255, "peak spread out");
        assert!(at(5, 4) > 0, "neighbour picked some up");
    }

    #[test]
    fn missing_file_is_an_error() {
        assert!(decode(Path::new(r"C:\definitely\not\here.png")).is_err());
    }
}
