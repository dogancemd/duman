//! Terminal wallpapers: an app-wide global holding the pictures from the
//! settings, decoded, downscaled and blurred on a background thread. The
//! defaults' picture is one slot shared by every profile that shows it; a
//! profile with a picture (or blur) of its own gets its own slot. The tint
//! over the picture is drawn by the views.

use std::collections::HashMap;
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

/// Which picture a terminal shows: `None` is the defaults' one, `Some(id)`
/// that of profile `id`.
pub type Slot = Option<String>;

/// The slot for terminals of profile `id`.
pub fn slot_for(settings: &Settings, id: &str) -> Slot {
    let own = settings.appearance_for(id).wallpaper();
    (own != settings.appearance.wallpaper()).then(|| id.to_owned())
}

#[derive(Default)]
struct Picture {
    /// Picture and blur the current (or pending) image is for.
    wanted: Option<(PathBuf, u8)>,
    image: Option<Arc<RenderImage>>,
    /// Decoded, unblurred picture, reused when only the blur changes.
    source: Option<(PathBuf, Arc<RgbaImage>)>,
    error: Option<String>,
    _task: Option<Task<()>>,
}

#[derive(Default)]
pub struct Wallpaper {
    slots: HashMap<Slot, Picture>,
}

impl Global for Wallpaper {}

impl Wallpaper {
    pub fn init(cx: &mut App) {
        cx.set_global(Self::default());
        sync(cx);
        cx.observe_global::<Settings>(sync).detach();
    }

    /// The picture to draw in `slot`, once loaded.
    pub fn image(cx: &App, slot: &Slot) -> Option<Arc<RenderImage>> {
        cx.global::<Self>().slots.get(slot)?.image.clone()
    }

    /// Why the picture of `slot` could not be shown.
    pub fn error(cx: &App, slot: &Slot) -> Option<String> {
        cx.global::<Self>().slots.get(slot)?.error.clone()
    }

    /// The picture for terminals of profile `id`.
    pub fn for_profile(cx: &App, id: &str) -> Option<Arc<RenderImage>> {
        Self::image(cx, &slot_for(Settings::get(cx), id))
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

/// Start loading the pictures that changed in the settings; drop slots no
/// longer used.
fn sync(cx: &mut App) {
    let s = Settings::get(cx);
    let mut wanted: HashMap<Slot, (PathBuf, u8)> = HashMap::new();
    if let Some(w) = s.appearance.wallpaper() {
        wanted.insert(None, w);
    }
    for p in s.all_profiles() {
        let slot = slot_for(s, &p.id);
        if slot.is_some()
            && let Some(w) = s.appearance_for(&p.id).wallpaper()
        {
            wanted.insert(slot, w);
        }
    }
    let unused: Vec<Arc<RenderImage>> = cx.update_global(|w: &mut Wallpaper, _| {
        let gone: Vec<Slot> = w
            .slots
            .keys()
            .filter(|k| !wanted.contains_key(*k))
            .cloned()
            .collect();
        gone.into_iter()
            .filter_map(|k| w.slots.remove(&k)?.image)
            .collect()
    });
    for image in unused {
        cx.drop_image(image, None);
    }
    for (slot, picture) in wanted {
        sync_slot(cx, slot, picture);
    }
}

fn sync_slot(cx: &mut App, slot: Slot, (path, blur): (PathBuf, u8)) {
    let wanted = Some((path.clone(), blur));
    let current = cx.global::<Wallpaper>().slots.get(&slot);
    if current.is_some_and(|p| p.wanted == wanted) {
        return;
    }
    let source = current
        .and_then(|p| p.source.as_ref())
        .filter(|(p, _)| *p == path)
        .map(|(_, img)| img.clone());
    let task_slot = slot.clone();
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
                let p = w.slots.get_mut(&task_slot)?;
                if p.wanted.as_ref() != Some(&(path.clone(), blur)) {
                    return None; // superseded
                }
                match result {
                    Ok((source, image)) => {
                        p.source = Some((path, source));
                        p.error = None;
                        p.image.replace(Arc::new(image))
                    }
                    Err(e) => {
                        tracing::warn!(path = %path.display(), "cannot load wallpaper: {e:#}");
                        p.source = None;
                        p.error = Some(format!("{e:#}"));
                        p.image.take()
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
        let p = w.slots.entry(slot).or_default();
        p.wanted = wanted;
        p._task = Some(task);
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
