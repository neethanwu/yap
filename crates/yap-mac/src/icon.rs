//! The menu bar icon: the speaking ball, drawn as template images so macOS tints it for
//! light and dark menu bars.
//!
//! Fade shapes with `opacity`, never `fill-opacity`: on macOS 27.2, NSImage draws a shape
//! with `fill-opacity` at full strength.

const BALL: &str = "M37.3 32.0C37.3 23.1 30.1 16.0 21.3 16.0C12.5 16.0 5.3 23.1 5.3 32.0C5.3 40.8 12.5 48.0 21.3 48.0C30.1 48.0 37.3 40.8 37.3 32.0ZM28.0 29.1C28.7 28.2 29.9 27.9 31.0 28.3C32.0 28.7 32.7 29.8 32.7 30.9C32.6 35.1 30.3 39.0 26.6 41.1C22.9 43.3 18.4 43.3 14.7 41.3C13.7 40.8 13.1 39.7 13.3 38.5C13.5 37.4 14.3 36.5 15.4 36.3C20.3 35.4 24.7 32.8 28.0 29.1Z";
const ARC1: &str = "M44.4 45.5C49.3 37.1 49.3 26.8 44.4 18.4C43.6 17.0 41.7 16.5 40.3 17.4C38.8 18.2 38.3 20.0 39.2 21.5C43.0 27.9 43.0 36.0 39.2 42.4C38.3 43.9 38.8 45.7 40.3 46.6C41.7 47.4 43.6 46.9 44.4 45.5Z";
const ARC2: &str = "M56.5 45.0C59.6 36.6 59.6 27.3 56.5 18.9C55.9 17.3 54.2 16.5 52.6 17.1C51.1 17.7 50.3 19.4 50.8 21.0C53.5 28.1 53.5 35.8 50.8 42.9C50.3 44.5 51.1 46.2 52.6 46.8C54.2 47.4 55.9 46.6 56.5 45.0Z";

/// Height in points. The view box is cropped to the mark's own height, so the ball comes
/// out about 16 pt across, the size of other menu bar icons.
pub const HEIGHT: f64 = 18.0;
/// The view box height: the mark spans y 14 to 50.
const BOX: f64 = 36.0;

/// From the left edge of any of these icons to the middle of the ball, in points.
pub const BALL_X: f64 = (21.3 - 4.0) * HEIGHT / BOX;

/// An icon: SVG text and its width in viewBox units.
pub struct Svg {
    pub text: String,
    pub width: f64,
}

fn svg(width: f64, body: &str) -> Svg {
    Svg {
        text: format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="4 14 {width} {BOX}">{body}</svg>"#,
            w = points(width),
            h = HEIGHT,
        ),
        width,
    }
}

/// A width in viewBox units, in points.
pub fn points(width: f64) -> f64 {
    width * HEIGHT / BOX
}

/// Idle: the ball alone.
pub fn ready() -> Svg {
    svg(35.0, &format!(r#"<path d="{BALL}"/>"#))
}

/// Frames of the icon giving a little as the update note's ball leaves it or comes back,
/// `GIVE_SECS` apart. The last one is the icon at rest.
pub const GIVE_SECS: f64 = 1.0 / 60.0;

/// The ball lets go: pulled down, then springs back.
pub fn letting_go() -> Vec<Svg> {
    give(
        20,
        &[(1.07, 0.88, 3.0), (0.96, 1.06, -2.0), (1.0, 1.0, 0.0)],
    )
}

/// The ball is back: a small bump upwards.
pub fn taking_back() -> Vec<Svg> {
    give(12, &[(1.06, 0.92, -2.0), (1.0, 1.0, 0.0)])
}

/// Move through `poses` (width, height, how far down) from rest, evenly over `frames`.
fn give(frames: usize, poses: &[(f64, f64, f64)]) -> Vec<Svg> {
    let pose = |i: usize| {
        if i == 0 {
            (1.0, 1.0, 0.0)
        } else {
            poses[i - 1]
        }
    };
    (1..=frames)
        .map(|f| {
            let at = (f * poses.len()) as f64 / frames as f64;
            let i = (at.ceil() as usize).clamp(1, poses.len());
            let t = at - (i - 1) as f64;
            let t = t * t * (3.0 - 2.0 * t);
            let (a, b) = (pose(i - 1), pose(i));
            let mix = |a: f64, b: f64| a + (b - a) * t;
            let (x, y, down) = (mix(a.0, b.0), mix(a.1, b.1), mix(a.2, b.2));
            svg(
                35.0,
                &format!(
                    r#"<path transform="translate(21.3 {:.2}) scale({x:.3} {y:.3}) translate(-21.3 -32)" d="{BALL}"/>"#,
                    32.0 + down
                ),
            )
        })
        .collect()
}

/// Frames in one breath of the speaking icon, shown `FRAME_SECS` apart.
pub const FRAMES: usize = 12;
pub const FRAME_SECS: f64 = 0.1;

/// Speaking: both arcs stay, and their ink rises and falls, as the mark does on the
/// settings page (opacity 1 → 0.35 → 1 over 1.2 s, the outer arc 0.2 s behind and at
/// half strength). All frames are the same width so the menu bar doesn't shift.
pub fn speaking(frame: usize) -> Svg {
    let cycle = FRAMES as f64 * FRAME_SECS;
    let ink = |t: f64| 0.675 + 0.325 * (std::f64::consts::TAU * t / cycle).cos();
    let t = frame as f64 * FRAME_SECS;
    let (a1, a2) = (ink(t), 0.5 * ink(t - 0.2));
    svg(
        56.0,
        &format!(
            r#"<path d="{BALL}"/><path d="{ARC1}" opacity="{a1:.2}"/><path d="{ARC2}" opacity="{a2:.2}"/>"#
        ),
    )
}

/// Sound off: a dimmed ball with one slash.
pub fn off() -> Svg {
    svg(
        56.0,
        &format!(
            r#"<path d="{BALL}" opacity="0.35"/><path d="M42 20L56 44" stroke="black" stroke-width="3" stroke-linecap="round"/>"#
        ),
    )
}

/// Something went wrong: the ball with a small dot.
pub fn trouble() -> Svg {
    svg(
        41.0,
        &format!(r#"<path d="{BALL}"/><circle cx="38.5" cy="18.5" r="4.5"/>"#),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_keep_one_width() {
        let w: Vec<f64> = (0..FRAMES).map(|f| speaking(f).width).collect();
        assert!(w.iter().all(|x| *x == w[0]));
        assert!(ready().text.contains(r#"height="18""#));
        // The note's nudge starts and ends on the idle icon, so nothing jumps.
        for frames in [letting_go(), taking_back()] {
            assert!(frames.iter().all(|f| f.width == ready().width));
            let end = &frames.last().unwrap().text;
            assert!(end.contains("translate(21.3 32.00) scale(1.000 1.000)"));
        }
    }
}
