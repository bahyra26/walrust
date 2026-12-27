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

#[cfg(test)]
mod tests {
    use super::*;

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
