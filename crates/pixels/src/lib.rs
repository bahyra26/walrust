//! Resizing pictures for the screen. The software renderer takes the nearest pixel, which
//! makes small photos blocky and large ones jagged, so they are drawn here at the size they
//! are shown in.
//!
//! A crate of its own, because Walrust is made small and this has to be fast: see the
//! profiles in `Cargo.toml`. So nothing here may be generic for its users, or the compiler
//! would make it small with them.

/// A part of a picture, in its own pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Part {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// The middle of a picture of `from`, in the shape of `to`.
pub fn middle(from: (u32, u32), to: (u32, u32)) -> Part {
    let (w, h) = (from.0 as f32, from.1 as f32);
    let scale = (w / to.0.max(1) as f32).min(h / to.1.max(1) as f32);
    let (width, height) = (to.0 as f32 * scale, to.1 as f32 * scale);
    Part {
        x: (w - width) / 2.,
        y: (h - height) / 2.,
        width,
        height,
    }
}

/// The largest size of the same shape as `from` that fits into `to`.
pub fn fitting(from: (u32, u32), to: (u32, u32)) -> (u32, u32) {
    let (w, h) = (from.0.max(1) as f32, from.1.max(1) as f32);
    let scale = (to.0 as f32 / w).min(to.1 as f32 / h);
    let side = |v: f32, most: u32| ((v * scale).round() as u32).clamp(1, most.max(1));
    (side(w, to.0), side(h, to.1))
}

/// Which pixels make up one of the new ones, and how much each counts.
struct Taps {
    first: usize,
    weights: Vec<f32>,
}

/// Enlarged by more than this, a picture is blurred instead of sharpened: it is a preview,
/// and its flaws should not be enlarged with it.
const BLUR_FROM: f32 = 2.5;

/// Mitchell and Netravali's family of filters: Catmull-Rom, or a B-spline to blur.
fn weight(x: f32, blur: bool) -> f32 {
    let (x, b) = (x.abs(), if blur { 1. } else { 0. });
    let c = (1. - b) / 2.;
    let sum = if x < 1. {
        ((12. - 9. * b - 6. * c) * x + (-18. + 12. * b + 6. * c)) * x * x + (6. - 2. * b)
    } else if x < 2. {
        (((-b - 6. * c) * x + (6. * b + 30. * c)) * x + (-12. * b - 48. * c)) * x
            + (8. * b + 24. * c)
    } else {
        0.
    };
    sum / 6.
}

/// For `count` new pixels in a row that show `length` old ones of `size` from `start`.
fn taps(start: f32, length: f32, count: usize, size: usize) -> Vec<Taps> {
    let step = length / count as f32;
    let blur = step * BLUR_FROM < 1.;
    // Smaller than it was: every old pixel must count, or fine lines come and go.
    let wide = step.max(1.);
    let one = |i: usize| {
        let center = start + (i as f32 + 0.5) * step;
        let first = (center - 2. * wide).floor().max(0.) as usize;
        let last = ((center + 2. * wide).ceil().max(1.) as usize).min(size);
        let first = first.min(size - 1);
        let mut weights: Vec<f32> = (first..last.max(first + 1))
            .map(|at| weight((at as f32 + 0.5 - center) / wide, blur))
            .collect();
        let sum: f32 = weights.iter().sum();
        if sum.abs() < 1e-3 {
            // Beyond the edge: the last pixel goes on.
            let each = 1. / weights.len() as f32;
            weights.fill(each);
        } else {
            weights.iter_mut().for_each(|w| *w /= sum);
        }
        Taps { first, weights }
    };
    (0..count).map(one).collect()
}

/// The red, green and blue of pixels that have blue first and a fourth byte.
pub fn rgb_of_bgra(line: &[u8], rgb: &mut [u8]) {
    let from = line.as_chunks::<4>().0;
    for (new, old) in rgb.as_chunks_mut::<3>().0.iter_mut().zip(from) {
        *new = [old[2], old[1], old[0]];
    }
}

/// Draws `part` of a picture with three bytes per pixel in the size `to`.
pub fn draw_rgb(from: &[u8], size: (u32, u32), part: Part, to: (u32, u32)) -> Vec<u8> {
    draw::<3>(from, size, part, to)
}

/// The same with a fourth byte for the cover, which the others are multiplied with already.
pub fn draw_rgba(from: &[u8], size: (u32, u32), part: Part, to: (u32, u32)) -> Vec<u8> {
    draw::<4>(from, size, part, to)
}

fn draw<const N: usize>(from: &[u8], size: (u32, u32), part: Part, to: (u32, u32)) -> Vec<u8> {
    let (sw, sh) = (size.0 as usize, size.1 as usize);
    let (w, h) = (to.0 as usize, to.1 as usize);
    let mut out = vec![0; w * h * N];
    if out.is_empty() || sw == 0 || from.len() < sw * sh * N {
        return out;
    }
    let across = taps(part.x, part.width, w, sw);
    let down = taps(part.y, part.height, h, sh);
    // Large ones in several threads, so that scrolling, moving and zooming stays fluent.
    let looked_at = (part.width * part.height) as usize;
    let threads = if w * h + looked_at > 250_000 { 4 } else { 1 };
    let rows = h.div_ceil(threads);
    std::thread::scope(|s| {
        for (out, down) in out.chunks_mut(rows * w * N).zip(down.chunks(rows)) {
            let across = &across;
            let mut work = move || strip::<N>(from, sw, across, down, out);
            if threads == 1 {
                work();
            } else {
                s.spawn(work);
            }
        }
    });
    out
}

fn strip<const N: usize>(from: &[u8], sw: usize, across: &[Taps], down: &[Taps], out: &mut [u8]) {
    // Four numbers per pixel in any case, as the processor adds four at once.
    let line = across.len();
    let first = down.iter().map(|t| t.first).min().unwrap_or(0);
    let end = down.iter().map(|t| t.first + t.weights.len()).max();
    let mut flat = vec![[0f32; 4]; (end.unwrap_or(first) - first) * line];
    for (y, row) in flat.chunks_exact_mut(line).enumerate() {
        let source = from[(first + y) * sw * N..][..sw * N].as_chunks::<N>().0;
        for (new, tap) in row.iter_mut().zip(across) {
            let mut sum = [0f32; 4];
            for (old, weight) in source[tap.first..].iter().zip(&tap.weights) {
                let mut four = [0u8; 4];
                four[..N].copy_from_slice(old);
                let four = four.map(f32::from);
                for (sum, old) in sum.iter_mut().zip(four) {
                    *sum += old * weight;
                }
            }
            *new = sum;
        }
    }
    let mut sum = vec![[0f32; 4]; line];
    for (out, tap) in out.chunks_exact_mut(line * N).zip(down) {
        sum.fill([0.; 4]);
        for (i, weight) in tap.weights.iter().enumerate() {
            let row = &flat[(tap.first - first + i) * line..][..line];
            for (sum, v) in sum.as_flattened_mut().iter_mut().zip(row.as_flattened()) {
                *sum += v * weight;
            }
        }
        for (out, sum) in out.as_chunks_mut::<N>().0.iter_mut().zip(&sum) {
            for (out, sum) in out.iter_mut().zip(sum) {
                *out = (sum + 0.5) as u8;
            }
        }
        if N == 4 {
            // Sharpening must not make a colour stronger than its cover.
            for p in out.as_chunks_mut::<4>().0 {
                let cover = p[3];
                p[..3].iter_mut().for_each(|c| *c = (*c).min(cover));
            }
        }
    }
}

/// One picture of a video as codecs have it: the brightness of each pixel, then colours that
/// four pixels share.
pub struct Nv12<'a> {
    pub bytes: &'a [u8],
    /// Bytes from one line to the next, and lines until the colours begin.
    pub stride: usize,
    pub lines: usize,
    /// The part of it that is the picture.
    pub size: (u32, u32),
}

/// A picture with three bytes per pixel as [`Nv12`] without gaps. Both sides are even.
pub fn nv12_of_rgb(rgb: &[u8], (width, height): (u32, u32)) -> Vec<u8> {
    let (w, h) = (width as usize & !1, height as usize & !1);
    let across = width as usize * 3;
    let mut out = vec![0; w * h * 3 / 2];
    if out.is_empty() || rgb.len() < across * h {
        return out;
    }
    let (bright, colours) = out.split_at_mut(w * h);
    for (line, to) in rgb.chunks_exact(across).zip(bright.chunks_exact_mut(w)) {
        for (&[r, g, b], y) in line.as_chunks::<3>().0.iter().zip(to) {
            let sum = 66 * i32::from(r) + 129 * i32::from(g) + 25 * i32::from(b);
            *y = (((sum + 128) >> 8) + 16) as u8;
        }
    }
    let pairs = rgb.chunks_exact(across * 2);
    for (two, to) in pairs.zip(colours.chunks_exact_mut(w)) {
        let (first, second) = two.split_at(across);
        let first = first.as_chunks::<6>().0.iter();
        let four = first.zip(second.as_chunks::<6>().0);
        for ((a, c), uv) in four.zip(to.as_chunks_mut::<2>().0) {
            let mean = |i: usize| {
                (i32::from(a[i]) + i32::from(a[i + 3]) + i32::from(c[i]) + i32::from(c[i + 3])) / 4
            };
            let (r, g, b) = (mean(0), mean(1), mean(2));
            *uv = [
                (((-38 * r - 74 * g + 112 * b + 128) >> 8) + 128) as u8,
                (((112 * r - 94 * g - 18 * b + 128) >> 8) + 128) as u8,
            ];
        }
    }
    out
}

/// The other way around, turned clockwise by `turns` quarters. `None` if bytes are missing.
pub fn rgb_of_nv12(from: &Nv12, turns: u8) -> Option<((u32, u32), Vec<u8>)> {
    let (w, h) = (from.size.0 as usize, from.size.1 as usize);
    let stride = from.stride;
    let needed = stride * from.lines + stride * h.div_ceil(2);
    if w == 0 || h == 0 || w > stride || h > from.lines || from.bytes.len() < needed {
        return None;
    }
    let (bright, colours) = from.bytes.split_at(stride * from.lines);
    let mut out = vec![0; w * h * 3];
    // Where a pixel goes: the first one, and the steps to the next one across and down.
    let (first, right, down) = match turns % 4 {
        0 => (0, 1, w as isize),
        1 => (h as isize - 1, h as isize, -1),
        2 => ((w * h) as isize - 1, -1, -(w as isize)),
        _ => ((h * (w - 1)) as isize, -(h as isize), 1),
    };
    let to = out.as_chunks_mut::<3>().0;
    for y in 0..h {
        let line = &bright[y * stride..][..w];
        let colours = &colours[y / 2 * stride..][..stride];
        let mut at = first + down * y as isize;
        for (x, &bright) in line.iter().enumerate() {
            let pair = x & !1;
            let u = i32::from(colours[pair]) - 128;
            let v = i32::from(colours.get(pair + 1).copied().unwrap_or(128)) - 128;
            let c = 298 * (i32::from(bright) - 16) + 128;
            let part = |sum: i32| (sum >> 8).clamp(0, 255) as u8;
            to[at as usize] = [
                part(c + 409 * v),
                part(c - 100 * u - 208 * v),
                part(c + 516 * u),
            ];
            at += right;
        }
    }
    let size = match turns % 2 {
        0 => from.size,
        _ => (from.size.1, from.size.0),
    };
    Some((size, out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_video_picture_keeps_its_colours_and_can_be_turned() {
        // Four fields of 2 by 2: red and green above, blue and grey below.
        let colour = |x: usize, y: usize| match (x / 2, y / 2) {
            (0, 0) => [220u8, 30, 40],
            (1, 0) => [30, 200, 60],
            (0, _) => [20, 40, 210],
            _ => [128, 128, 128],
        };
        let rgb: Vec<u8> = (0..16).flat_map(|i| colour(i % 4, i / 4)).collect();
        let bytes = nv12_of_rgb(&rgb, (4, 4));
        let from = |size| Nv12 {
            bytes: &bytes,
            stride: 4,
            lines: 4,
            size,
        };
        let near = |a: &[u8], b: [u8; 3]| a.iter().zip(b).all(|(a, b)| a.abs_diff(b) < 6);
        let corners = |turns| {
            let ((w, h), out) = rgb_of_nv12(&from((4, 4)), turns).unwrap();
            assert_eq!((w, h), (4, 4));
            [0, 3, 12, 15].map(|i| <[u8; 3]>::try_from(&out[i * 3..][..3]).unwrap())
        };
        let (red, green, blue, grey) = (colour(0, 0), colour(3, 0), colour(0, 3), colour(3, 3));
        for (turns, wanted) in [
            (0, [red, green, blue, grey]),
            (1, [blue, red, grey, green]),
            (2, [grey, blue, green, red]),
            (3, [green, grey, red, blue]),
        ] {
            let found = corners(turns);
            assert!(
                found.iter().zip(wanted).all(|(a, b)| near(a, b)),
                "{turns} {found:?}"
            );
        }
        // Only a part of it, on its side.
        let (size, out) = rgb_of_nv12(&from((4, 2)), 1).unwrap();
        assert!(size == (2, 4) && out.len() == 24 && near(&out[..3], red));
        assert!(rgb_of_nv12(&from((4, 6)), 0).is_none() && rgb_of_nv12(&from((0, 0)), 0).is_none());
    }

    const fn whole(w: f32, h: f32) -> Part {
        Part {
            x: 0.,
            y: 0.,
            width: w,
            height: h,
        }
    }

    #[test]
    fn the_same_size_stays_as_it_is() {
        let from: Vec<u8> = (0..5 * 4 * 3).map(|i| (i * 37 % 256) as u8).collect();
        assert_eq!(draw::<3>(&from, (5, 4), whole(5., 4.), (5, 4)), from);
    }

    #[test]
    fn one_colour_stays_one_colour_in_every_size() {
        let from = [90u8, 160, 230].repeat(7 * 3);
        for to in [(1, 1), (3, 9), (60, 40), (900, 500)] {
            let new = draw::<3>(&from, (7, 3), whole(7., 3.), to);
            assert_eq!(new, [90u8, 160, 230].repeat((to.0 * to.1) as usize));
        }
        // Also at and beyond the edge.
        let edge = Part {
            x: 6.9,
            y: 2.9,
            width: 3.,
            height: 3.,
        };
        assert_eq!(draw::<3>(&from, (7, 3), edge, (2, 1)), from[..6]);
    }

    #[test]
    fn a_small_preview_has_no_steps_when_it_is_enlarged() {
        let from = [0u8, 0, 0, 255, 255, 255];
        let new = draw::<3>(&from, (2, 1), whole(2., 1.), (200, 1));
        let bright: Vec<i32> = new.chunks(3).map(|p| p[0].into()).collect();
        assert!(bright.windows(2).all(|p| (0..=4).contains(&(p[1] - p[0]))));
        assert!(bright[0] < 60 && bright[199] > 195);
    }

    #[test]
    fn a_photo_keeps_its_shape() {
        assert_eq!(fitting((400, 200), (100, 100)), (100, 50));
        assert_eq!(fitting((96, 96), (640, 900)), (640, 640));
        assert_eq!(fitting((10_000, 1), (50, 50)), (50, 1));
        assert_eq!(middle((400, 200), (100, 100)), {
            Part {
                x: 100.,
                y: 0.,
                width: 200.,
                height: 200.,
            }
        });
    }
}
