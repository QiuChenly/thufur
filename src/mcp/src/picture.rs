//! Screenshots as tools send them: fitted for a vision model, or a region
//! of the last one closer up.
use crate::base64;
use serde_json::{Value, json};
use std::borrow::Cow;

/// A picture of the guest in packed RGB.
pub struct Picture {
    pub rgb: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

/// The longest side and the most pixels a picture is sent with. Claude's
/// vision scales a larger image down to fit them, and a model that sees an
/// image smaller than it was sent gives positions in pixels other than the
/// ones the tools take.
const SIDE: f64 = 1568.0;
const PIXELS: f64 = 1_150_000.0;

/// The size a `width` × `height` picture is sent at.
fn fit(width: u32, height: u32) -> (u32, u32) {
    let (w, h) = (f64::from(width), f64::from(height));
    let scale = (SIDE / w.max(h)).min((PIXELS / (w * h)).sqrt()).min(1.0);
    let side = |length: f64| ((length * scale).round() as u32).max(1);
    (side(w), side(h))
}

/// The `source` rectangle of `picture`, its left, top, width and height, as
/// `size` pixels, each the mean of the ones it covers.
pub(crate) fn resample(
    picture: &Picture,
    source: (u32, u32, u32, u32),
    size: (u32, u32),
) -> Vec<u8> {
    let (left, top, width, height) = source;
    let span = |index: u32, count: u32, length: u32, start: u32| {
        let at =
            |index: u32| start + (u64::from(index) * u64::from(length) / u64::from(count)) as u32;
        let first = at(index);
        first..at(index + 1).max(first + 1)
    };
    let stride = picture.width as usize * 3;
    let mut rgb = Vec::with_capacity(size.0 as usize * size.1 as usize * 3);
    for y in 0..size.1 {
        let rows = span(y, size.1, height, top);
        for x in 0..size.0 {
            let columns = span(x, size.0, width, left);
            let mut sum = [0u64; 3];
            for row in rows.clone() {
                let line = &picture.rgb[row as usize * stride..][..stride];
                for pixel in line[columns.start as usize * 3..columns.end as usize * 3].chunks(3) {
                    for (total, &value) in sum.iter_mut().zip(pixel) {
                        *total += u64::from(value);
                    }
                }
            }
            let count = u64::from(rows.end - rows.start) * u64::from(columns.end - columns.start);
            rgb.extend(sum.map(|total| (total / count) as u8));
        }
    }
    rgb
}

/// The `source` rectangle of `picture` as a PNG of `size`, and a line that
/// gives that size and then `note`.
fn sent(
    picture: &Picture,
    source: (u32, u32, u32, u32),
    size: (u32, u32),
    note: &str,
) -> Vec<Value> {
    let rgb = match source == (0, 0, picture.width, picture.height)
        && size == (picture.width, picture.height)
    {
        true => Cow::Borrowed(&picture.rgb),
        false => Cow::Owned(resample(picture, source, size)),
    };
    let png = thufur_vmm_protocol::png::from_rgb(&rgb, size.0, size.1);
    vec![
        json!({"type": "image", "data": base64::encode(&png), "mimeType": "image/png"}),
        json!({"type": "text", "text": format!("{}×{} pixels{note}.", size.0, size.1)}),
    ]
}

/// `screenshot`'s answer from a picture of the display: all of it fitted
/// for a vision model, or with the argument `region` a part of `frame`, the
/// last screenshot's size, closer up. Returns the size positions are given
/// in from then on, which a region leaves as `frame`.
pub fn screenshot(
    picture: &Picture,
    arguments: &Value,
    frame: Option<(u32, u32)>,
) -> Result<(Vec<Value>, (u32, u32)), String> {
    let scale = match arguments["scale"].as_f64() {
        None => 1.0,
        Some(scale) if (0.25..=1.0).contains(&scale) => scale,
        Some(_) => return Err("scale must be from 0.25 to 1".into()),
    };
    let fit = |width, height| {
        let (width, height) = fit(width, height);
        let side = |length: u32| ((f64::from(length) * scale).round() as u32).max(1);
        (side(width), side(height))
    };
    let whole = (0, 0, picture.width, picture.height);
    let full = fit(picture.width, picture.height);
    if arguments["region"].is_null() {
        let note = match full == (picture.width, picture.height) {
            true => String::new(),
            false => format!(
                ", scaled from the display's {}×{}",
                picture.width, picture.height
            ),
        };
        return Ok((sent(picture, whole, full, &note), full));
    }
    let bounds: Vec<f64> = (arguments["region"].as_array().into_iter().flatten())
        .filter_map(Value::as_f64)
        .collect();
    let &[x0, y0, x1, y1] = &bounds[..] else {
        return Err("region is four numbers: left, top, right and bottom".into());
    };
    let frame = frame.unwrap_or(full);
    let place = |value: f64, length: u32, across: u32| {
        (value * f64::from(length) / f64::from(across)).clamp(0.0, f64::from(length)) as u32
    };
    let (left, right) = (
        place(x0, picture.width, frame.0),
        place(x1, picture.width, frame.0),
    );
    let (top, bottom) = (
        place(y0, picture.height, frame.1),
        place(y1, picture.height, frame.1),
    );
    if right <= left || bottom <= top {
        return Err(
            "region's right and bottom must lie beyond its left and top, on the display".into(),
        );
    }
    let source = (left, top, right - left, bottom - top);
    let note = format!(
        " of the region {x0},{y0} to {x1},{y1}; click, drag and scroll still take the last \
         screenshot's {}×{} pixels",
        frame.0, frame.1
    );
    Ok((sent(picture, source, fit(source.2, source.3), &note), frame))
}

/// A guest window's picture, fitted like a screenshot.
pub fn window_picture(picture: &Picture) -> Vec<Value> {
    let whole = (0, 0, picture.width, picture.height);
    let note = " of the window; click, drag and scroll still take the last screenshot's pixels";
    sent(picture, whole, fit(picture.width, picture.height), note)
}
