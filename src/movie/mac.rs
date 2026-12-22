use std::path::Path;

use eframe::egui::ColorImage;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{AnyThread, MainThreadMarker};
use objc2_av_foundation::*;
use objc2_core_media::kCMTimeZero;
use objc2_core_video::*;
use objc2_foundation::{NSArray, NSDictionary, NSNumber, NSString, NSURL, ns_string};

use super::{fit, picture};
use crate::meta::Texts;

pub struct Player {
    asset: Retained<AVURLAsset>,
    item: Retained<AVPlayerItem>,
    player: Retained<AVPlayer>,
    /// Where pictures come from, and the quarter turns they need; once the movie is ready.
    output: Option<(Retained<AVPlayerItemVideoOutput>, u8)>,
    max: [u32; 2],
    playing: bool,
}

// SAFETY, for all of the below: plain calls, made on the main thread as AVFoundation wants.
impl Player {
    pub fn open(path: &Path, max: [u32; 2]) -> Result<Self, String> {
        let main = MainThreadMarker::new().ok_or("not on the main thread")?;
        let url = NSURL::from_file_path(path).ok_or("unusable file name")?;
        unsafe {
            let asset = AVURLAsset::URLAssetWithURL_options(&url, None);
            // Loaded before the item says it is ready, so that reading them never waits.
            let keys = ["tracks", "commonMetadata", "metadata", "creationDate"].map(NSString::from_str);
            let item = AVPlayerItem::playerItemWithAsset_automaticallyLoadedAssetKeys(
                &asset,
                Some(&NSArray::from_retained_slice(&keys)),
                main,
            );
            let player = AVPlayer::playerWithPlayerItem(Some(&item), main);
            Ok(Self { asset, item, player, output: None, max, playing: false })
        }
    }

    pub fn poll(&mut self) -> Result<Option<ColorImage>, String> {
        unsafe {
            match self.item.status() {
                AVPlayerItemStatus::Failed => {
                    let error = self.item.error().map(|e| e.localizedDescription().to_string());
                    return Err(error.unwrap_or("can't be played".into()));
                }
                AVPlayerItemStatus::ReadyToPlay => {}
                _ => return Ok(None),
            }
            if self.output.is_none() {
                self.output = Some(self.connect()?);
            }
            let Some((output, turns)) = &self.output else { return Ok(None) };
            let now = self.item.currentTime();
            if !output.hasNewPixelBufferForItemTime(now) {
                return Ok(None);
            }
            let Some(buffer) = output.copyPixelBufferForItemTime_itemTimeForDisplay(now, std::ptr::null_mut()) else {
                return Ok(None);
            };
            if CVPixelBufferLockBaseAddress(&buffer, CVPixelBufferLockFlags::ReadOnly) != 0 {
                return Ok(None);
            }
            let size = [CVPixelBufferGetWidth(&buffer), CVPixelBufferGetHeight(&buffer)];
            let stride = CVPixelBufferGetBytesPerRow(&buffer);
            let start = CVPixelBufferGetBaseAddress(&buffer) as *const u8;
            let image = (!start.is_null())
                .then(|| picture(std::slice::from_raw_parts(start, stride * size[1]), stride, size, *turns));
            CVPixelBufferUnlockBaseAddress(&buffer, CVPixelBufferLockFlags::ReadOnly);
            Ok(image)
        }
    }

    unsafe fn connect(&self) -> Result<(Retained<AVPlayerItemVideoOutput>, u8), String> {
        unsafe {
            let video = AVMediaTypeVideo.ok_or("no video support")?;
            #[allow(deprecated)] // The replacement is for when it isn't loaded yet.
            let track = self.asset.tracksWithMediaType(video).firstObject().ok_or("no picture in this movie")?;
            // Phones store upright movies sideways, with a note to turn them.
            let t = track.preferredTransform();
            let turns = (t.b.atan2(t.a) / std::f64::consts::FRAC_PI_2).round().rem_euclid(4.0) as u8;
            let natural = track.naturalSize();
            let [w, h] = self.max;
            let max = if turns % 2 == 1 { [h, w] } else { [w, h] };
            let [w, h] = fit([natural.width, natural.height], max);
            let format = NSNumber::new_u32(kCVPixelFormatType_32BGRA);
            let (w, h) = (NSNumber::new_usize(w), NSNumber::new_usize(h));
            // What Core Video calls kCVPixelBufferPixelFormatTypeKey and so on.
            let attributes = NSDictionary::<NSString, AnyObject>::from_slices(
                &[ns_string!("PixelFormatType"), ns_string!("Width"), ns_string!("Height")],
                &[&format as &AnyObject, &w, &h],
            );
            let output = AVPlayerItemVideoOutput::initWithPixelBufferAttributes(
                AVPlayerItemVideoOutput::alloc(),
                Some(&attributes),
            );
            self.item.addOutput(&output);
            Ok((output, turns))
        }
    }

    pub fn texts(&self) -> Texts {
        #[allow(deprecated)] // As above.
        unsafe {
            let items = self.asset.commonMetadata();
            let find = |key: Option<&'static AVMetadataKey>| {
                let found = items.iter().find(|i| i.commonKey().as_deref() == key)?;
                Some(found.stringValue()?.to_string())
            };
            // The usual places in an MP4, which aren't counted as common.
            let all = self.asset.metadata();
            let find_mp4 = |id: Option<&'static AVMetadataIdentifier>| {
                let found = AVMetadataItem::metadataItemsFromArray_filteredByIdentifier(&all, id?);
                Some(found.firstObject()?.stringValue()?.to_string())
            };
            Texts::from_movie(
                find(AVMetadataCommonKeyTitle),
                find(AVMetadataCommonKeyDescription)
                    .or_else(|| find_mp4(Some(ns_string!("itsk/desc"))))
                    .or_else(|| find_mp4(AVMetadataIdentifieriTunesMetadataUserComment)),
                self.asset.creationDate().and_then(|d| Some(d.stringValue()?.to_string())),
            )
        }
    }

    pub fn set_playing(&mut self, playing: bool) {
        if self.playing != playing {
            self.playing = playing;
            unsafe { if playing { self.player.play() } else { self.player.pause() } }
        }
    }

    /// The player pauses by itself at the end.
    pub fn ended(&self) -> bool {
        self.playing && unsafe { self.player.timeControlStatus() } == AVPlayerTimeControlStatus::Paused
    }

    pub fn restart(&mut self) {
        unsafe {
            self.player.seekToTime(kCMTimeZero);
            self.player.play();
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        unsafe { self.player.pause() };
    }
}
