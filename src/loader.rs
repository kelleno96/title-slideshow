//! Finds pictures and movies in a folder, and decodes the pictures on background threads.

use std::cmp::Ordering;
use std::collections::HashSet;
use std::io::BufReader;
use std::iter::Peekable;
use std::path::{Path, PathBuf};
use std::str::Chars;
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Condvar, Mutex};

use eframe::egui::{self, ColorImage};
use image::{DynamicImage, ImageDecoder, ImageReader, imageops::FilterType};

const EXTENSIONS: &[&str] = &["jpg", "jpeg", "jfif", "png", "gif", "bmp", "webp", "tif", "tiff"];

/// Pictures and movies in `dir`, in Explorer-like order. Subfolders are used only if
/// `dir` has none of its own.
pub fn list_files(dir: &Path, recurse: bool) -> Vec<PathBuf> {
    let (mut files, mut dirs) = (Vec::new(), Vec::new());
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if entry.file_name().to_string_lossy().starts_with('.') {
            continue; // includes the "._name" files macOS leaves on USB sticks
        }
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            dirs.push(path);
        } else if crate::movie::is_movie(&path)
            || path
                .extension()
                .is_some_and(|e| EXTENSIONS.contains(&e.to_string_lossy().to_lowercase().as_str()))
        {
            files.push(path);
        }
    }
    let key = |p: &PathBuf| p.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
    files.sort_by(|a, b| natural_cmp(&key(a), &key(b)));
    if files.is_empty() && recurse {
        dirs.sort_by(|a, b| natural_cmp(&key(a), &key(b)));
        files = dirs.iter().flat_map(|d| list_files(d, true)).collect();
    }
    files
}

/// Compare so that "photo 9" sorts before "photo 10".
fn natural_cmp(a: &str, b: &str) -> Ordering {
    fn number(it: &mut Peekable<Chars>) -> String {
        let mut s = String::new();
        while let Some(c) = it.next_if(char::is_ascii_digit) {
            s.push(c);
        }
        s.trim_start_matches('0').to_owned()
    }
    let (mut x, mut y) = (a.chars().peekable(), b.chars().peekable());
    loop {
        let ord = match (x.peek(), y.peek()) {
            (Some(c), Some(d)) if c.is_ascii_digit() && d.is_ascii_digit() => {
                let (m, n) = (number(&mut x), number(&mut y));
                m.len().cmp(&n.len()).then(m.cmp(&n))
            }
            (None, None) => return a.cmp(b),
            _ => x.next().cmp(&y.next()),
        };
        if ord != Ordering::Equal {
            return ord;
        }
    }
}

pub struct Picture {
    pub image: ColorImage,
    pub texts: crate::meta::Texts,
}

/// Decode, rotate upright, and shrink to fit within `max` pixels.
pub fn load(path: &Path, max: [u32; 2]) -> Result<Picture, String> {
    let open = || -> image::ImageResult<_> {
        // Trust the content over the extension: misnamed files are common.
        let file = BufReader::new(std::fs::File::open(path)?);
        let mut decoder = ImageReader::new(file).with_guessed_format()?.into_decoder()?;
        let exif = decoder.exif_metadata().ok().flatten();
        let xmp = decoder.xmp_metadata().ok().flatten();
        let iptc = decoder.iptc_metadata().ok().flatten();
        let texts = crate::meta::read(exif.as_deref(), xmp.as_deref(), iptc.as_deref());
        let orientation = decoder.orientation().ok();
        let mut img = DynamicImage::from_decoder(decoder)?;
        if let Some(o) = orientation {
            img.apply_orientation(o);
        }
        Ok((img, texts))
    };
    let (mut img, texts) = open().map_err(|e| e.to_string())?;
    if img.width() > max[0] || img.height() > max[1] {
        img = img.resize(max[0], max[1], FilterType::Triangle);
    }
    let img = img.into_rgba8();
    let size = [img.width() as usize, img.height() as usize];
    Ok(Picture { image: ColorImage::from_rgba_unmultiplied(size, img.as_raw()), texts })
}

#[derive(Default)]
struct Queue {
    /// Pictures to load, most urgent first.
    wanted: Vec<usize>,
    /// Being loaded, or loaded but not yet collected by `poll`.
    busy: HashSet<usize>,
    max: [u32; 2],
    closed: bool,
}

type Shared = Arc<(Mutex<Queue>, Condvar)>;

/// Loads pictures of one folder. Dropping it stops its threads.
pub struct Loader {
    shared: Shared,
    results: Receiver<(usize, Result<Picture, String>)>,
}

impl Loader {
    pub fn new(files: Arc<Vec<PathBuf>>, ctx: egui::Context) -> Self {
        let shared: Shared = Default::default();
        let (tx, results) = channel();
        for _ in 0..2 {
            let (shared, files, tx, ctx) = (shared.clone(), files.clone(), tx.clone(), ctx.clone());
            std::thread::spawn(move || {
                let (lock, cond) = &*shared;
                loop {
                    let (i, max) = {
                        let mut q = lock.lock().unwrap();
                        loop {
                            if q.closed {
                                return;
                            }
                            if !q.wanted.is_empty() {
                                let i = q.wanted.remove(0);
                                q.busy.insert(i);
                                break (i, q.max);
                            }
                            q = cond.wait(q).unwrap();
                        }
                    };
                    // A corrupt file must not take the whole show down.
                    let result = std::panic::catch_unwind(|| load(&files[i], max))
                        .unwrap_or_else(|_| Err("corrupt picture".into()));
                    if tx.send((i, result)).is_err() {
                        return;
                    }
                    ctx.request_repaint();
                }
            });
        }
        Self { shared, results }
    }

    /// The next finished picture, if any.
    pub fn poll(&self) -> Option<(usize, Result<Picture, String>)> {
        let done = self.results.try_recv().ok()?;
        self.shared.0.lock().unwrap().busy.remove(&done.0);
        Some(done)
    }

    /// Replace the list of pictures to load next.
    pub fn request(&self, wanted: impl Iterator<Item = usize>, max: [u32; 2]) {
        let mut q = self.shared.0.lock().unwrap();
        q.max = max;
        q.wanted = wanted.filter(|i| !q.busy.contains(i)).collect();
        if !q.wanted.is_empty() {
            self.shared.1.notify_all();
        }
    }
}

impl Drop for Loader {
    fn drop(&mut self) {
        self.shared.0.lock().unwrap().closed = true;
        self.shared.1.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn natural_order() {
        let mut v = ["b", "photo 10", "photo 9", "photo 009a", "a", "1_x", "01"];
        v.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(v, ["01", "1_x", "a", "b", "photo 9", "photo 009a", "photo 10"]);
    }

    /// Checks a real folder: `PICTURES=/path cargo test --release -- --ignored --nocapture`
    #[test]
    #[ignore = "needs a folder of pictures"]
    fn real_folder() {
        let mut files = list_files(Path::new(&std::env::var("PICTURES").unwrap()), true);
        files.retain(|f| !crate::movie::is_movie(f));
        let next = std::sync::atomic::AtomicUsize::new(0);
        let (found, failed) = (Mutex::new([0; 3]), Mutex::new(Vec::new()));
        std::thread::scope(|s| {
            for _ in 0..6 {
                s.spawn(|| {
                    while let Some(f) = files.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                        match load(f, [1920, 1080]) {
                            Ok(p) => {
                                let t = [p.texts.title, p.texts.description, p.texts.date];
                                let mut found = found.lock().unwrap();
                                (0..3).for_each(|n| found[n] += t[n].is_some() as usize);
                            }
                            Err(e) => failed.lock().unwrap().push((f, e)),
                        }
                    }
                });
            }
        });
        println!("{} pictures; with title, description, date: {:?}; failed: {:?}", files.len(), found.lock().unwrap(), failed.lock().unwrap());
        assert!(failed.lock().unwrap().is_empty());
    }
}
