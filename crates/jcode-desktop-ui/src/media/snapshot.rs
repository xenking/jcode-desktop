pub(crate) fn render(window: &gpui::Window) -> anyhow::Result<image::RgbaImage> {
    rgba(window.render_to_image()?)
}

fn rgba(frame: gpui::BgraImage) -> anyhow::Result<image::RgbaImage> {
    let size = frame.size();
    let mut pixels = frame.into_bytes();
    for pixel in pixels.chunks_exact_mut(4) {
        pixel.swap(0, 2);
    }
    image::RgbaImage::from_raw(size.width.into(), size.height.into(), pixels)
        .ok_or_else(|| anyhow::anyhow!("invalid frame dimensions"))
}

#[test]
fn screenshot_preserves_color_and_straight_alpha() {
    let frame = gpui::BgraImage::from_bgra(2, 1, vec![15, 30, 55, 90, 210, 0, 10, 255]).unwrap();
    let image = rgba(frame).unwrap();
    assert_eq!(image.dimensions(), (2, 1));
    assert_eq!(image.into_raw(), [55, 30, 15, 90, 10, 0, 210, 255]);
}
