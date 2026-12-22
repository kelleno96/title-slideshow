use std::path::Path;

use eframe::egui::ColorImage;

use crate::meta::Texts;

/// Stands in on systems whose movies aren't supported.
pub struct Player;

impl Player {
    pub fn open(_: &Path, _: [u32; 2]) -> Result<Self, String> {
        Err("movies are not supported on this system".into())
    }
    pub fn poll(&mut self) -> Result<Option<ColorImage>, String> {
        Ok(None)
    }
    pub fn texts(&self) -> Texts {
        Texts::default()
    }
    pub fn set_playing(&mut self, _: bool) {}
    pub fn ended(&self) -> bool {
        true
    }
    pub fn restart(&mut self) {}
}
