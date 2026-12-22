//! Plays movies, with their sound, using what the computer already has: Media
//! Foundation on Windows and AVFoundation on a Mac. Which movies play is up to them.
//!
//! Each has a `Player` that opens paused, and hands over a picture whenever there is a
//! new one to show; the first one means the movie is ready.

use std::path::Path;

#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
pub use mac::Player;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use self::windows::Player;

#[cfg(not(any(windows, target_os = "macos")))]
mod none;
#[cfg(not(any(windows, target_os = "macos")))]
pub use none::Player;

const EXTENSIONS: &[&str] = &[
    "mp4", "m4v", "mov", "qt", "avi", "wmv", "asf", "mkv", "webm", "mpg", "mpeg", "3gp", "3g2", "mts", "m2ts",
];

pub fn is_movie(path: &Path) -> bool {
    path.extension().is_some_and(|e| EXTENSIONS.contains(&e.to_string_lossy().to_lowercase().as_str()))
}

/// The size to show a movie at: its own, or smaller to fit within `max` pixels.
#[cfg(any(windows, target_os = "macos"))]
fn fit(size: [f64; 2], max: [u32; 2]) -> [usize; 2] {
    let scale = (max[0] as f64 / size[0]).min(max[1] as f64 / size[1]).min(1.0);
    size.map(|v| ((v * scale).round() as usize).max(1))
}

/// Makes a picture from rows of blue, green, red and an unused byte, each row `stride`
/// bytes long, turned clockwise by a number of quarter turns.
#[cfg(any(windows, target_os = "macos"))]
fn picture(bytes: &[u8], stride: usize, [w, h]: [usize; 2], turns: u8) -> eframe::egui::ColorImage {
    use eframe::egui::{Color32, ColorImage};
    let color = |p: &[u8]| Color32::from_rgb(p[2], p[1], p[0]);
    let at = |x: usize, y: usize| color(&bytes[y * stride + x * 4..][..4]);
    let mut pixels = Vec::with_capacity(w * h);
    match turns {
        1 => (0..w).for_each(|x| pixels.extend((0..h).rev().map(|y| at(x, y)))),
        2 => (0..h).rev().for_each(|y| pixels.extend((0..w).rev().map(|x| at(x, y)))),
        3 => (0..w).rev().for_each(|x| pixels.extend((0..h).map(|y| at(x, y)))),
        _ => bytes.chunks(stride).take(h).for_each(|row| pixels.extend(row[..w * 4].chunks_exact(4).map(color))),
    }
    ColorImage::new(if turns % 2 == 1 { [h, w] } else { [w, h] }, pixels)
}

#[cfg(all(test, any(windows, target_os = "macos")))]
mod tests {
    use super::*;

    #[test]
    fn fits() {
        assert_eq!(fit([3840.0, 2160.0], [1920, 1200]), [1920, 1080]);
        assert_eq!(fit([640.0, 480.0], [1920, 1080]), [640, 480]);
    }

    #[test]
    fn turns() {
        // Two rows of three, with a spare pixel at the end of each row.
        let bytes: Vec<u8> = [1, 2, 3, 0, 4, 5, 6, 0].iter().flat_map(|&v| [0, 0, v, 0]).collect();
        let turned = |n| {
            let p = picture(&bytes, 16, [3, 2], n);
            (p.resolution(), p.pixels().iter().map(|c| c.r()).collect::<Vec<_>>())
        };
        assert_eq!(turned(0), ([3, 2], vec![1, 2, 3, 4, 5, 6]));
        assert_eq!(turned(1), ([2, 3], vec![4, 1, 5, 2, 6, 3]));
        assert_eq!(turned(2), ([3, 2], vec![6, 5, 4, 3, 2, 1]));
        assert_eq!(turned(3), ([2, 3], vec![3, 6, 2, 5, 1, 4]));
    }
}
