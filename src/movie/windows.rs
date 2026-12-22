use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui::ColorImage;
use windows::Win32::Foundation::{FILETIME, PROPERTYKEY, RECT, S_OK, SYSTEMTIME};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8X8_UNORM;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::Storage::EnhancedStorage::{PKEY_Comment, PKEY_Media_DateEncoded, PKEY_Title};
use windows::Win32::System::Com::StructuredStorage::{PropVariantToFileTime, PropVariantToStringAlloc};
use windows::Win32::System::Com::*;
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::System::Time::FileTimeToSystemTime;
use windows::Win32::System::Variant::PSTF_LOCAL;
use windows::Win32::UI::Shell::PropertiesSystem::{GPS_DEFAULT, IPropertyStore, SHGetPropertyStoreFromParsingName};
use windows::core::{BSTR, HRESULT, HSTRING, IUnknown, Interface, PCWSTR, implement, s, w};

use super::{fit, picture};
use crate::meta::Texts;

/// What the window and the movie's own thread tell each other.
#[derive(Default)]
struct Shared {
    playing: AtomicBool,
    restart: AtomicBool,
    closed: AtomicBool,
    ended: AtomicBool,
    news: Mutex<News>,
}

#[derive(Default)]
struct News {
    frame: Option<ColorImage>,
    texts: Texts,
    error: Option<String>,
}

/// Dropping it stops its thread.
pub struct Player(Arc<Shared>);

impl Player {
    pub fn open(path: &Path, max: [u32; 2]) -> Result<Self, String> {
        let shared = Arc::new(Shared::default());
        let (path, theirs) = (path.to_owned(), shared.clone());
        std::thread::spawn(move || {
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(path, max, &theirs)));
            if let Err(e) = result.unwrap_or_else(|_| Err("corrupt movie".into())) {
                theirs.news.lock().unwrap().error = Some(e);
            }
        });
        Ok(Self(shared))
    }

    pub fn poll(&mut self) -> Result<Option<ColorImage>, String> {
        let mut news = self.0.news.lock().unwrap();
        match &news.error {
            Some(e) => Err(e.clone()),
            None => Ok(news.frame.take()),
        }
    }

    pub fn texts(&self) -> Texts {
        std::mem::take(&mut self.0.news.lock().unwrap().texts)
    }

    pub fn set_playing(&mut self, playing: bool) {
        self.0.playing.store(playing, Relaxed);
    }

    pub fn ended(&self) -> bool {
        self.0.ended.load(Relaxed)
    }

    pub fn restart(&mut self) {
        self.0.ended.store(false, Relaxed);
        self.0.restart.store(true, Relaxed);
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.0.closed.store(true, Relaxed);
    }
}

fn run(path: PathBuf, max: [u32; 2], shared: &Shared) -> Result<(), String> {
    // SAFETY: COM is started before, and ended after, everything that uses it.
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok().map_err(|e| e.message())?;
        let result = play(&path, max, shared);
        CoUninitialize();
        result
    }
}

/// The parts of Media Foundation not reached through COM. Some editions of Windows come
/// without it, and the program must still start there, so it is only looked up when needed.
struct Foundation {
    create_attributes: unsafe extern "system" fn(*mut Option<IMFAttributes>, u32) -> HRESULT,
    create_file: unsafe extern "system" fn(
        MF_FILE_ACCESSMODE,
        MF_FILE_OPENMODE,
        MF_FILE_FLAGS,
        PCWSTR,
        *mut Option<IMFByteStream>,
    ) -> HRESULT,
}

impl Foundation {
    unsafe fn start() -> windows::core::Result<Self> {
        // SAFETY: the types are those of the functions so named. It is never stopped or
        // unloaded: other movies may be using it.
        unsafe {
            let library = LoadLibraryW(w!("mfplat.dll"))?;
            let find = |name| GetProcAddress(library, name).ok_or_else(windows::core::Error::from_thread);
            let startup: unsafe extern "system" fn(u32, u32) -> HRESULT =
                std::mem::transmute(find(s!("MFStartup"))?);
            startup(MF_VERSION, MFSTARTUP_FULL).ok()?;
            Ok(Self {
                create_attributes: std::mem::transmute(find(s!("MFCreateAttributes"))?),
                create_file: std::mem::transmute(find(s!("MFCreateFile"))?),
            })
        }
    }
}

/// Required, but asking the engine how it is doing is simpler.
#[implement(IMFMediaEngineNotify)]
struct Ignore;

impl IMFMediaEngineNotify_Impl for Ignore_Impl {
    fn EventNotify(&self, _: u32, _: usize, _: u32) -> windows::core::Result<()> {
        Ok(())
    }
}

/// Shuts the engine down however playing ends; it would otherwise never go away.
struct Engine(IMFMediaEngineEx);

impl Drop for Engine {
    fn drop(&mut self) {
        // SAFETY: plain call.
        let _ = unsafe { self.0.Shutdown() };
    }
}

unsafe fn open(path: &Path) -> windows::core::Result<Engine> {
    // SAFETY: plain calls, with pointers that outlive them.
    unsafe {
        let foundation = Foundation::start()?;
        let mut attributes = None;
        (foundation.create_attributes)(&mut attributes, 2).ok()?;
        let attributes = attributes.ok_or_else(windows::core::Error::empty)?;
        let notify: IMFMediaEngineNotify = Ignore.into();
        attributes.SetUnknown(&MF_MEDIA_ENGINE_CALLBACK, &notify)?;
        attributes.SetUINT32(&MF_MEDIA_ENGINE_VIDEO_OUTPUT_FORMAT, DXGI_FORMAT_B8G8R8X8_UNORM.0 as u32)?;
        let factory: IMFMediaEngineClassFactory =
            CoCreateInstance(&CLSID_MFMediaEngineClassFactory, None, CLSCTX_INPROC_SERVER)?;
        let engine = Engine(factory.CreateInstance(0, &attributes)?.cast()?);
        engine.0.SetPreload(MF_MEDIA_ENGINE_PRELOAD_AUTOMATIC)?;
        // Opened as a file, because in an address "#" and "%" have a meaning. The name is
        // then only a hint at the format.
        let mut file = None;
        let name = HSTRING::from(path);
        (foundation.create_file)(
            MF_ACCESSMODE_READ,
            MF_OPENMODE_FAIL_IF_NOT_EXIST,
            MF_FILEFLAGS_NONE,
            PCWSTR(name.as_ptr()),
            &mut file,
        )
        .ok()?;
        let hint = path.to_string_lossy().replace(['#', '%', '?'], "_");
        // This starts loading. Calling Load as well would look for a file named by the hint.
        engine.0.SetSourceFromByteStream(file.as_ref(), &BSTR::from(hint))?;
        Ok(engine)
    }
}

unsafe fn play(path: &Path, max: [u32; 2], shared: &Shared) -> Result<(), String> {
    // SAFETY: plain calls, with pointers that outlive them.
    unsafe {
        shared.news.lock().unwrap().texts = texts(path).unwrap_or_default();
        let holder = open(path).map_err(|e| e.message())?;
        let engine = &holder.0;
        let mut canvas: Option<(IWICBitmap, [usize; 2])> = None;
        let mut ready_since = None;
        let mut shown = false;
        let mut playing = false;
        while !shared.closed.load(Relaxed) {
            if let Ok(error) = engine.GetError() {
                let why = error.GetExtendedErrorCode().err().map_or(String::new(), |e| e.message());
                return Err(format!("can't be played (reason {}) {why}", error.GetErrorCode()));
            }
            if shared.restart.swap(false, Relaxed) {
                engine.SetCurrentTime(0.0).and_then(|_| engine.Play()).map_err(|e| e.message())?;
            }
            let wanted = shared.playing.load(Relaxed);
            if wanted != playing {
                playing = wanted;
                if playing { engine.Play() } else { engine.Pause() }.map_err(|e| e.message())?;
            }
            if engine.GetReadyState() >= MF_MEDIA_ENGINE_READY_HAVE_CURRENT_DATA.0 as u16 {
                let since = *ready_since.get_or_insert_with(Instant::now);
                if canvas.is_none() {
                    canvas = Some(make_canvas(engine, max)?);
                }
                let Some((bitmap, size)) = &canvas else { continue };
                // Called directly, because the wrapper hides the "nothing new" answer.
                let mut time = 0;
                let tick = (Interface::vtable(engine).base__.OnVideoStreamTick)(engine.as_raw(), &mut time);
                // The first picture may not be announced while paused.
                let overdue = !shown && since.elapsed() > Duration::from_millis(500);
                if (tick == S_OK || overdue)
                    && let Ok(frame) = grab(engine, bitmap, *size)
                {
                    shared.news.lock().unwrap().frame = Some(frame);
                    shown = true;
                }
            }
            shared.ended.store(engine.IsEnded().as_bool() && !shared.restart.load(Relaxed), Relaxed);
            std::thread::sleep(Duration::from_millis(if playing { 4 } else { 15 }));
        }
        Ok(())
    }
}

unsafe fn make_canvas(engine: &IMFMediaEngineEx, max: [u32; 2]) -> Result<(IWICBitmap, [usize; 2]), String> {
    // SAFETY: plain calls, with pointers that outlive them.
    unsafe {
        let (mut w, mut h) = (0, 0);
        let known = engine.GetNativeVideoSize(Some(&mut w), Some(&mut h));
        if !engine.HasVideo().as_bool() || known.is_err() || w == 0 || h == 0 {
            // Also what happens when only the sound can be decoded.
            return Err("no picture, or one this computer can't decode".into());
        }
        let (mut w, h) = (w as f64, h as f64);
        // Camcorders store pictures narrower than they should look. A big difference is
        // instead a movie that was turned upright, which the size already allows for.
        let (mut x, mut y) = (0, 0);
        if engine.GetVideoAspectRatio(Some(&mut x), Some(&mut y)).is_ok() && x > 0 && y > 0 {
            let wide = h * x as f64 / y as f64;
            if (0.63..1.6).contains(&(wide / w)) {
                w = wide;
            }
        }
        let size = fit([w, h], max);
        let make = || {
            let factory: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
            factory.CreateBitmap(size[0] as u32, size[1] as u32, &GUID_WICPixelFormat32bppBGR, WICBitmapCacheOnDemand)
        };
        Ok((make().map_err(|e: windows::core::Error| e.message())?, size))
    }
}

unsafe fn grab(engine: &IMFMediaEngineEx, bitmap: &IWICBitmap, size: [usize; 2]) -> windows::core::Result<ColorImage> {
    // SAFETY: plain calls, with pointers that outlive them.
    unsafe {
        let [w, h] = size;
        let whole = RECT { left: 0, top: 0, right: w as i32, bottom: h as i32 };
        engine.TransferVideoFrame(&bitmap.cast::<IUnknown>()?, None, &whole, None)?;
        let mut bytes = vec![0; w * h * 4];
        bitmap.CopyPixels(std::ptr::null(), w as u32 * 4, &mut bytes)?;
        Ok(picture(&bytes, w * 4, size, 0))
    }
}

/// The texts that Explorer shows, and lets people edit, under Properties > Details.
unsafe fn texts(path: &Path) -> windows::core::Result<Texts> {
    // SAFETY: plain calls; the text is freed by the function that made room for it.
    unsafe {
        let store: IPropertyStore = SHGetPropertyStoreFromParsingName(&HSTRING::from(path), None, GPS_DEFAULT)?;
        let text = |key: &PROPERTYKEY| {
            let text = PropVariantToStringAlloc(&store.GetValue(key).ok()?).ok()?;
            let copy = text.to_string().ok();
            CoTaskMemFree(Some(text.0 as _));
            copy
        };
        let date = || {
            let value = store.GetValue(&PKEY_Media_DateEncoded).ok()?;
            let time: FILETIME = PropVariantToFileTime(&value, PSTF_LOCAL).ok()?;
            let mut t = SYSTEMTIME::default();
            FileTimeToSystemTime(&time, &mut t).ok()?;
            Some(format!("{}-{}-{}", t.wYear, t.wMonth, t.wDay))
        };
        Ok(Texts::from_movie(text(&PKEY_Title), text(&PKEY_Comment), date()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The test movie is 3 seconds long and stored sideways: red ends up above blue.
    #[test]
    fn plays_upright_to_the_end() {
        // The name would go wrong as part of an address.
        let path = std::env::temp_dir().join("title-slideshow test #1 100%.mp4");
        std::fs::write(&path, include_bytes!("../../ci/turned.mp4")).unwrap();
        let mut player = Player::open(&path, [1920, 1080]).unwrap();
        let start = Instant::now();
        let next = |player: &mut Player| loop {
            if let Some(frame) = player.poll().unwrap() {
                return frame;
            }
            assert!(start.elapsed() < Duration::from_secs(20), "no picture");
            std::thread::sleep(Duration::from_millis(5));
        };
        let frame = next(&mut player);
        let [w, h] = frame.resolution();
        let color = |y: usize| frame.pixels()[y * w + w / 2];
        let (top, bottom) = (color(h / 4), color(h * 3 / 4));
        println!("{w}x{h}, top {top:?}, bottom {bottom:?}");
        assert_eq!([w, h], [360, 640]);
        assert!(top.r() > 200 && top.b() < 60 && bottom.b() > 200 && bottom.r() < 60);
        let texts = player.texts();
        assert_eq!(texts.title.as_deref(), Some("A movie title"));
        assert_eq!(texts.description.as_deref(), Some("A movie comment"));

        std::thread::sleep(Duration::from_millis(300));
        assert!(!player.ended(), "it must wait to be played");
        player.set_playing(true);
        next(&mut player);
        while !player.ended() {
            player.poll().unwrap();
            assert!(start.elapsed() < Duration::from_secs(30), "it never ended");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn refuses_what_is_not_a_movie() {
        let path = std::env::temp_dir().join("title-slideshow broken.mp4");
        std::fs::write(&path, b"not a movie").unwrap();
        let mut player = Player::open(&path, [1920, 1080]).unwrap();
        let start = Instant::now();
        while player.poll().is_ok() {
            assert!(start.elapsed() < Duration::from_secs(20), "no error");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}
