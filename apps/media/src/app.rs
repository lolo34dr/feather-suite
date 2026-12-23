use crate::subtitles::{self, Cue};
use feather_native::*;
use std::cell::{Cell, RefCell};
use std::fs;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use windows::core::{implement, Error, Interface, HRESULT, PCSTR, PCWSTR, PROPVARIANT};
use windows::Win32::Foundation::{FreeLibrary, BOOL, E_FAIL, HMODULE, HWND};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32,
};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};

const OPEN: u16 = 1;
const PLAY: u16 = 2;
const EXIT: u16 = 3;
const FULL: u16 = 4;
const CAPTIONS: u16 = 5;
const AUDIO: u16 = 6;
const DEFAULT: u16 = 7;

struct AudioTrack {
    index: u32,
    label: String,
    selected: bool,
}

fn audio_tracks(item: &IMFPMediaItem) -> windows::core::Result<Vec<AudioTrack>> {
    // SAFETY: All Media Foundation interfaces are scoped to this player's UI apartment.
    unsafe {
        let source: IMFMediaSource = item.GetObject()?.cast()?;
        let description = source.CreatePresentationDescriptor()?;
        let count = item.GetNumberOfStreams()?.min(256);
        let mut tracks = Vec::new();
        for index in 0..count {
            let mut enabled = BOOL(0);
            let mut descriptor = None;
            description.GetStreamDescriptorByIndex(index, &mut enabled, &mut descriptor)?;
            let Some(descriptor) = descriptor else {
                continue;
            };
            if descriptor.GetMediaTypeHandler()?.GetMajorType()? == MFMediaType_Audio {
                let language = item
                    .GetStreamAttribute(index, &MF_SD_LANGUAGE)
                    .ok()
                    .and_then(|value| windows::core::BSTR::try_from(&value).ok());
                let mut label = format!("Audio track {}", tracks.len() + 1);
                if let Some(language) = language.filter(|language| !language.is_empty()) {
                    label.push_str(&format!(" ({language})"));
                }
                tracks.push(AudioTrack {
                    index,
                    label,
                    selected: item.GetStreamSelection(index)?.as_bool(),
                });
            }
        }
        Ok(tracks)
    }
}
const VIDEO_PAINT: u32 = WM_APP + 2;
const POSITION_TIMER: usize = 1;
const SEEK_STEPS: i64 = 10_000;
const TICKS_PER_SECOND: i64 = 10_000_000;
const COMPONENTS: &str = "Windows Media Foundation could not start. If you use a Windows N edition, install the Media Feature Pack in Windows Optional Features, then restart Windows.";

type CreatePlayer = unsafe extern "system" fn(
    PCWSTR,
    BOOL,
    MFP_CREATION_OPTIONS,
    *mut std::ffi::c_void,
    HWND,
    *mut *mut std::ffi::c_void,
) -> HRESULT;

struct Library {
    module: HMODULE,
    create: CreatePlayer,
}

impl Library {
    fn open() -> windows::core::Result<Self> {
        // SAFETY: Load from System32 only. The resolved function has the documented MFPlay
        // ABI. The module stays loaded for the entire lifetime of every player it creates.
        unsafe {
            let module = LoadLibraryExW(
                PCWSTR(wide("mfplay.dll").as_ptr()),
                None,
                LOAD_LIBRARY_SEARCH_SYSTEM32,
            )?;
            let Some(proc) = GetProcAddress(module, PCSTR(c"MFPCreateMediaPlayer".as_ptr().cast()))
            else {
                let error = Error::from_win32();
                let _ = FreeLibrary(module);
                return Err(error);
            };
            let create =
                std::mem::transmute::<unsafe extern "system" fn() -> isize, CreatePlayer>(proc);
            Ok(Self { module, create })
        }
    }
}

impl Drop for Library {
    fn drop(&mut self) {
        // SAFETY: This owns one LoadLibraryExW reference. All players have shut down.
        unsafe {
            let _ = FreeLibrary(self.module);
        }
    }
}

enum Event {
    Ready,
    Playing,
    Paused,
    Seeked,
    Ended,
    Error(String),
}

#[implement(IMFPMediaPlayerCallback)]
struct Callback {
    window: Window,
    events: Sender<Event>,
}

impl IMFPMediaPlayerCallback_Impl for Callback_Impl {
    fn OnMediaPlayerEvent(&self, event: *const MFP_EVENT_HEADER) {
        // SAFETY: MFPlay supplies the header and its associated event data for this callback.
        // Match the tag before reading the larger structure, and never retain its pointers.
        let result = unsafe {
            let Some(header) = event.as_ref() else { return };
            if let Err(error) = header.hrEvent.ok() {
                if error.code() == MF_E_CANNOT_CREATE_SINK {
                    Event::Error(format!("Windows could not create an audio or video output. Check that you have an active playback device and that Windows Audio is running.

{error}"))
                } else {
                    Event::Error(error.to_string())
                }
            } else {
                match header.eEventType {
                    MFP_EVENT_TYPE_MEDIAITEM_CREATED => {
                        let created = &*event.cast::<MFP_MEDIAITEM_CREATED_EVENT>();
                        let result = header
                            .pMediaPlayer
                            .as_ref()
                            .zip(created.pMediaItem.as_ref())
                            .ok_or_else(|| {
                                Error::new(E_FAIL, "Windows returned no playable media item.")
                            })
                            .and_then(|(player, item)| player.SetMediaItem(item));
                        match result {
                            Ok(()) => return,
                            Err(error) => Event::Error(error.to_string()),
                        }
                    }
                    MFP_EVENT_TYPE_MEDIAITEM_SET => Event::Ready,
                    MFP_EVENT_TYPE_PLAY => Event::Playing,
                    MFP_EVENT_TYPE_PAUSE | MFP_EVENT_TYPE_STOP => Event::Paused,
                    MFP_EVENT_TYPE_POSITION_SET => Event::Seeked,
                    MFP_EVENT_TYPE_PLAYBACK_ENDED => Event::Ended,
                    MFP_EVENT_TYPE_ERROR => Event::Error("Windows could not play the file.".into()),
                    MFP_EVENT_TYPE_ACQUIRE_USER_CREDENTIAL => Event::Error(
                        "Choose a local file that does not require credentials.".into(),
                    ),
                    _ => return,
                }
            }
        };
        if self.events.send(result).is_ok() {
            self.window.post(WM_WORK);
        }
    }
}

struct Playback {
    player: IMFPMediaPlayer,
    events: Receiver<Event>,
}

impl Drop for Playback {
    fn drop(&mut self) {
        // SAFETY: The player is owned by the UI apartment and is shut down there before release.
        unsafe {
            let _ = self.player.Shutdown();
        }
    }
}

#[derive(Default)]
struct Player {
    video: Cell<Window>,
    open: Cell<Window>,
    play: Cell<Window>,
    seek: Cell<Window>,
    volume: Cell<Window>,
    volume_label: Cell<Window>,
    status: Cell<Window>,
    library: RefCell<Option<Library>>,
    playback: RefCell<Option<Playback>>,
    resolving: RefCell<Option<Job<Result<PathBuf, String>>>>,
    duration: Cell<i64>,
    playing: Cell<bool>,
    ready: Cell<bool>,
    ended: Cell<bool>,
    dragging: Cell<bool>,
    full: Fullscreen,
    full_button: Cell<Window>,
    audio_button: Cell<Window>,
    caption_button: Cell<Window>,
    subtitle_text: Cell<Window>,
    cues: RefCell<Vec<Cue>>,
    captions_on: Cell<bool>,
    caption_job: RefCell<Option<Job<std::io::Result<Vec<Cue>>>>>,
    position: Cell<i64>,
    resume: Cell<Option<(i64, bool)>>,
}

fn local_media(path: PathBuf) -> Result<PathBuf, String> {
    let path = std::path::absolute(path).map_err(|error| error.to_string())?;
    let metadata = fs::metadata(&path)
        .map_err(|error| format!("Could not open {}.\n\n{error}", path.display()))?;
    if !metadata.is_file() {
        return Err("Choose a regular media file.".into());
    }
    Ok(path)
}

fn time(value: i64) -> String {
    let seconds = value.max(0) / TICKS_PER_SECOND;
    if seconds >= 3600 {
        format!(
            "{}:{:02}:{:02}",
            seconds / 3600,
            seconds / 60 % 60,
            seconds % 60
        )
    } else {
        format!("{}:{:02}", seconds / 60, seconds % 60)
    }
}

impl Player {
    fn layout(&self, window: Window) {
        let r = window.client();
        let scale = |units| window.scale(units);
        let margin = scale(8);
        let row = scale(33);
        let bar = if self.full.active() { 0 } else { scale(92) };
        let captions = if self.captions_on.get() { scale(48) } else { 0 };
        let y = (r.bottom - bar).max(0);
        self.video.get().place(0, 0, r.right, y - captions);
        self.subtitle_text.get().show(captions > 0);
        self.subtitle_text
            .get()
            .place(margin, y - captions, r.right - 2 * margin, captions);
        let controls = [
            (&self.open, 73),
            (&self.play, 78),
            (&self.audio_button, 75),
            (&self.caption_button, 94),
            (&self.full_button, 101),
        ];
        let mut x = margin;
        for (control, width) in controls {
            control.get().show(bar > 0);
            control.get().place(x, y + margin, scale(width), row);
            x += scale(width + 4);
        }
        for control in [&self.seek, &self.volume, &self.volume_label, &self.status] {
            control.get().show(bar > 0);
        }
        self.status.get().place(
            x + margin,
            y + margin + scale(3),
            r.right - x - 2 * margin,
            row,
        );
        self.seek
            .get()
            .place(margin, y + row + 2 * margin, r.right - scale(185), row);
        self.volume_label.get().place(
            r.right - scale(174),
            y + row + 2 * margin + scale(5),
            scale(60),
            row,
        );
        self.volume
            .get()
            .place(r.right - scale(115), y + row + 2 * margin, scale(106), row);
        self.video.get().invalidate();
    }

    fn show_caption(&self) {
        let position = self.position.get();
        let text = self
            .cues
            .borrow()
            .iter()
            .rev()
            .find(|cue| cue.start <= position && position < cue.end)
            .map(|cue| cue.text.replace('\n', "\r\n"))
            .unwrap_or_default();
        self.subtitle_text.get().set_text(text);
    }

    fn captions(&self, window: Window) {
        if self.caption_job.borrow().is_some() {
            return;
        }
        let mut options = vec![
            (1, "Off", !self.captions_on.get()),
            (2, "Open subtitle file...", false),
        ];
        if !self.cues.borrow().is_empty() {
            options.push((3, "Loaded subtitle track", self.captions_on.get()));
        }
        match popup(window, self.caption_button.get(), &options) {
            Some(id @ (1 | 3)) => {
                self.captions_on.set(id == 3);
                self.show_caption();
                self.layout(window);
            }
            Some(2) => {
                let filter = wide("Subtitles\0*.srt;*.vtt;*.ass\0All files\0*.*\0\0");
                match window.file_dialog(false, &filter, None, None) {
                    Ok(Some(path)) => match Job::start(window, move || subtitles::load(&path)) {
                        Ok(job) => *self.caption_job.borrow_mut() = Some(job),
                        Err(error) => window.error(&error.to_string()),
                    },
                    Ok(None) => {}
                    Err(error) => window.error(&error.to_string()),
                }
            }
            _ => {}
        }
    }

    fn choose_audio(&self, window: Window) {
        let Some(player) = self.player().filter(|_| self.ready.get()) else {
            return;
        };
        // SAFETY: Reads the selected media item from the current UI apartment.
        let Ok(item) = (unsafe { player.GetMediaItem() }) else {
            return;
        };
        let tracks = match audio_tracks(&item) {
            Ok(tracks) if !tracks.is_empty() => tracks,
            _ => {
                window.message(
                    "Windows did not provide selectable audio tracks for this file.",
                    "Feather Media",
                    MB_OK | MB_ICONINFORMATION,
                );
                return;
            }
        };
        let menu: Vec<_> = tracks
            .iter()
            .enumerate()
            .map(|(index, track)| ((index + 1) as u16, track.label.as_str(), track.selected))
            .collect();
        let Some(selected) = popup(window, self.audio_button.get(), &menu) else {
            return;
        };
        let chosen = &tracks[usize::from(selected - 1)];
        if chosen.selected {
            return;
        }
        let state = (self.position.get(), self.playing.get());
        // SAFETY: Stream selections belong to this media item. SetMediaItem applies them
        // asynchronously. The ready event restores the previous clock and play/pause state.
        let result = unsafe {
            tracks
                .iter()
                .try_for_each(|track| {
                    item.SetStreamSelection(track.index, track.index == chosen.index)
                })
                .and_then(|()| player.SetMediaItem(&item))
        };
        match result {
            Ok(()) => {
                self.resume.set(Some(state));
                self.set_playing(window, false);
            }
            Err(error) => window.error(&format!(
                "Could not select the audio track.

{error}"
            )),
        }
    }

    fn set_playing(&self, window: Window, playing: bool) {
        self.playing.set(playing);
        self.play
            .get()
            .set_text(if playing { "Pause" } else { "Play" });
        self.play.get().set_button_art(
            if playing { Icon::Pause } else { Icon::Play },
            ButtonStyle::Primary,
        );
        // SAFETY: The timer is attached to this live UI window and uses WM_TIMER, not a callback.
        unsafe {
            if playing {
                SetTimer(window.raw(), POSITION_TIMER, 250, None);
            } else {
                KillTimer(window.raw(), POSITION_TIMER);
            }
        }
    }

    fn player(&self) -> Option<IMFPMediaPlayer> {
        self.playback
            .borrow()
            .as_ref()
            .map(|playback| playback.player.clone())
    }

    fn reset(&self, window: Window) {
        self.ready.set(false);
        self.ended.set(false);
        self.dragging.set(false);
        self.position.set(0);
        self.resume.set(None);
        self.duration.set(0);
        self.set_playing(window, false);
        self.play.get().enable(false);
        self.seek.get().enable(false);
        self.seek.get().send(TBM_SETPOS, 1, 0);
        let old = self.playback.borrow_mut().take();
        drop(old);
        self.video.get().invalidate();
    }

    fn initialize(&self, window: Window, path: PathBuf) -> windows::core::Result<()> {
        self.reset(window);
        if self.library.borrow().is_none() {
            *self.library.borrow_mut() =
                Some(Library::open().map_err(|error| {
                    Error::new(error.code(), format!("{COMPONENTS}\n\n{error}"))
                })?);
        }
        let create = self.library.borrow().as_ref().unwrap().create;
        let (sender, events) = mpsc::channel();
        let callback: IMFPMediaPlayerCallback = Callback {
            window,
            events: sender,
        }
        .into();
        // SAFETY: MFPlay creates the player in the UI COM apartment. The callback and output
        // storage are live for creation. A successful non-null return transfers one COM reference.
        let player = unsafe {
            let mut raw = std::ptr::null_mut();
            create(
                PCWSTR::null(),
                BOOL(0),
                MFP_OPTION_NONE,
                callback.as_raw(),
                HWND(self.video.get().raw()),
                &mut raw,
            )
            .ok()
            .map_err(|error| Error::new(error.code(), format!("{COMPONENTS}\n\n{error}")))?;
            if raw.is_null() {
                return Err(Error::new(E_FAIL, COMPONENTS));
            }
            IMFPMediaPlayer::from_raw(raw)
        };
        *self.playback.borrow_mut() = Some(Playback {
            player: player.clone(),
            events,
        });
        let mut title = path.file_name().unwrap_or_default().to_os_string();
        title.push(" - Feather Media");
        window.set_text(title);
        self.status.get().set_text("Opening media...");
        // SAFETY: MFPlay owns the asynchronous request and copies its path during this call.
        unsafe { player.CreateMediaItemFromURL(PCWSTR(wide(path).as_ptr()), false, 0, None) }
            .map_err(|error| {
                Error::new(
                    error.code(),
                    format!("Windows could not open this media file.\n\n{error}"),
                )
            })
    }

    fn error(&self, window: Window, text: &str) {
        self.reset(window);
        self.status.get().set_text("Open a local media file.");
        window.set_text("Feather Media");
        window.error(text);
    }

    fn begin(&self, window: Window, path: PathBuf) {
        if self.resolving.borrow().is_some() {
            return;
        }
        match Job::start(window, move || local_media(path)) {
            Ok(job) => *self.resolving.borrow_mut() = Some(job),
            Err(error) => window.error(&error.to_string()),
        }
    }

    fn finish(&self, window: Window) {
        let captions = self.caption_job.borrow().as_ref().and_then(Job::poll);
        if let Some(captions) = captions {
            self.caption_job.borrow_mut().take();
            match captions.and_then(|result| result) {
                Ok(cues) => {
                    *self.cues.borrow_mut() = cues;
                    self.captions_on.set(true);
                    self.show_caption();
                    self.layout(window);
                }
                Err(error) => window.error(&format!(
                    "Could not read the subtitles.

{error}"
                )),
            }
        }
        let resolved = self.resolving.borrow().as_ref().and_then(Job::poll);
        if let Some(resolved) = resolved {
            self.resolving.borrow_mut().take();
            match resolved
                .map_err(|error| error.to_string())
                .and_then(|result| result)
            {
                Ok(path) => {
                    self.cues.borrow_mut().clear();
                    self.caption_job.borrow_mut().take();
                    self.captions_on.set(false);
                    self.layout(window);
                    if let Err(error) = self.initialize(window, path) {
                        self.error(window, &error.message());
                    }
                }
                Err(error) => window.error(&error),
            }
        }
        loop {
            let event = self
                .playback
                .borrow()
                .as_ref()
                .and_then(|playback| playback.events.try_recv().ok());
            let Some(event) = event else { break };
            match event {
                Event::Ready => {
                    let Some(player) = self.player() else { continue };
                    // SAFETY: The player is ready and belongs to this UI apartment.
                    let duration = unsafe { player.GetDuration(&MFP_POSITIONTYPE_100NS) }
                        .ok().and_then(|value| i64::try_from(&value).ok()).unwrap_or(0);
                    self.duration.set(duration.max(0));
                    self.ready.set(true);
                    self.play.get().enable(true);
                    self.seek.get().enable(duration > 0);
                    if duration > 0 {
                        let step = (5 * TICKS_PER_SECOND * SEEK_STEPS / duration).clamp(1, SEEK_STEPS / 10);
                        self.seek.get().send(TBM_SETLINESIZE, 0, step as isize);
                        self.seek.get().send(TBM_SETPAGESIZE, 0, (SEEK_STEPS / 10) as isize);
                    }
                    self.set_volume(window);
                    if !self.ready.get() { continue; }
                    // SAFETY: Playback and position updates are queued on this player's apartment.
                    let result = unsafe {
                        if let Some((position, playing)) = self.resume.take() {
                            if position > 0 && duration > 0 {
                                let _ = player.SetPosition(&MFP_POSITIONTYPE_100NS, &PROPVARIANT::from(position.min(duration)));
                            }
                            if playing { player.Play() } else { Ok(()) }
                        } else { player.Play() }
                    };
                    if let Err(error) = result { self.error(window, &error.to_string()); }
                }
                Event::Playing => {
                    self.ended.set(false);
                    self.set_playing(window, true);
                    self.update_position();
                }
                Event::Paused => {
                    self.set_playing(window, false);
                    self.update_position();
                }
                Event::Seeked => {
                    self.update_position();
                    self.video.get().invalidate();
                }
                Event::Ended => {
                    self.ended.set(true);
                    self.set_playing(window, false);
                    self.update_position();
                }
                Event::Error(error) => self.error(window, &format!("Windows could not play this file. It may be damaged, protected, use an unsupported codec, or require Windows media components.\n\n{error}")),
            }
        }
    }

    fn toggle(&self, window: Window) {
        if !self.ready.get() {
            return;
        }
        let Some(player) = self.player() else { return };
        // SAFETY: The player lives in this apartment. Playback commands are asynchronous.
        let result = unsafe {
            if self.playing.get() {
                player.Pause()
            } else if self.ended.replace(false) && self.duration.get() > 0 {
                player
                    .SetPosition(&MFP_POSITIONTYPE_100NS, &PROPVARIANT::from(0i64))
                    .and_then(|()| player.Play())
            } else {
                player.Play()
            }
        };
        if let Err(error) = result {
            window.error(&format!("Could not change playback state.\n\n{error}"));
        }
    }

    fn set_volume(&self, window: Window) {
        let Some(player) = self.player() else { return };
        let level = self.volume.get().send(TBM_GETPOS, 0, 0) as f32 / 100.0;
        // SAFETY: The player lives in this apartment and the trackbar constrains the value.
        if let Err(error) = unsafe { player.SetVolume(level) } {
            window.error(&format!("Could not change volume.\n\n{error}"));
        }
    }

    fn update_position(&self) {
        if self.dragging.get() {
            return;
        }
        let Some(player) = self.player() else { return };
        let duration = self.duration.get();
        let position = if self.ended.get() {
            duration
        } else {
            // SAFETY: The player belongs to this apartment, and the variant owns its value.
            unsafe { player.GetPosition(&MFP_POSITIONTYPE_100NS) }
                .ok()
                .and_then(|value| i64::try_from(&value).ok())
                .unwrap_or(0)
        };
        self.position.set(position);
        if self.captions_on.get() {
            self.show_caption();
        }
        if duration > 0 {
            let slider = (i128::from(position.clamp(0, duration)) * i128::from(SEEK_STEPS)
                / i128::from(duration)) as isize;
            self.seek.get().send(TBM_SETPOS, 1, slider);
            self.status
                .get()
                .set_text(format!("{} / {}", time(position), time(duration)));
        } else {
            self.status.get().set_text(time(position));
        }
    }

    fn seek_to(&self, window: Window) {
        let duration = self.duration.get();
        if duration <= 0 {
            return;
        }
        let Some(player) = self.player() else { return };
        let step = self.seek.get().send(TBM_GETPOS, 0, 0) as i64;
        let position = (i128::from(duration) * i128::from(step) / i128::from(SEEK_STEPS)) as i64;
        self.ended.set(false);
        // SAFETY: The timestamp variant lives through the call on this player's apartment.
        if let Err(error) =
            unsafe { player.SetPosition(&MFP_POSITIONTYPE_100NS, &PROPVARIANT::from(position)) }
        {
            self.update_position();
            window.error(&format!("Could not seek in this file.\n\n{error}"));
        }
    }

    fn command(&self, window: Window, id: u16) {
        match id {
            OPEN => {
                let filter = wide("Media files\0*.mp4;*.mkv;*.avi;*.mov;*.webm;*.wmv;*.mpeg;*.ts;*.mp3;*.m4a;*.aac;*.flac;*.wav;*.ogg;*.opus\0All files\0*.*\0\0");
                match window.file_dialog(false, &filter, None, None) {
                    Ok(Some(path)) => self.begin(window, path),
                    Ok(None) => {}
                    Err(error) => window.error(&error.to_string()),
                }
            }
            PLAY => self.toggle(window),
            FULL => {
                self.full.toggle(window);
                self.layout(window);
            }
            CAPTIONS => self.captions(window),
            AUDIO => self.choose_audio(window),
            DEFAULT => default_apps(window, Some(FileApp::Media)),
            EXIT => window.close(),
            _ => {}
        }
    }
}

unsafe extern "system" fn video_proc(
    window: HWND,
    message: u32,
    w: windows::Win32::Foundation::WPARAM,
    l: windows::Win32::Foundation::LPARAM,
    id: usize,
    parent: usize,
) -> windows::Win32::Foundation::LRESULT {
    // SAFETY: The subclass is installed and removed on the UI thread, and parent is the
    // live owner of the child. Forward the paint first so the player's repaint stays visible.
    unsafe {
        if message == WM_NCDESTROY {
            let _ = RemoveWindowSubclass(window, Some(video_proc), id);
        }
        let result = DefSubclassProc(window, message, w, l);
        if message == WM_PAINT {
            SendMessageW(parent as _, VIDEO_PAINT, 0, 0);
        }
        result
    }
}

impl App for Player {
    fn min_size(&self) -> (i32, i32) {
        (640, 350)
    }

    fn message(&self, window: Window, msg: u32, w: WPARAM, l: LPARAM) -> Option<LRESULT> {
        match msg {
            WM_CREATE => {
                menus(
                    window,
                    &[
                        (
                            "&File",
                            &[
                                (OPEN, "&Open...\tCtrl+O"),
                                (DEFAULT, "Set as &default..."),
                                (EXIT, "E&xit"),
                            ],
                        ),
                        (
                            "&Playback",
                            &[
                                (PLAY, "&Play / Pause\tSpace"),
                                (FULL, "&Fullscreen\tF11"),
                                (AUDIO, "&Audio tracks"),
                                (CAPTIONS, "&Subtitles"),
                            ],
                        ),
                    ],
                );
                self.video
                    .set(window.child("STATIC", "", 0, SS_BLACKRECT, 0));
                self.open
                    .set(window.button("Open...", OPEN, Icon::Open, ButtonStyle::Standard));
                self.play
                    .set(window.button("Play", PLAY, Icon::Play, ButtonStyle::Primary));
                self.full_button.set(window.button(
                    "Fullscreen",
                    FULL,
                    Icon::Full,
                    ButtonStyle::Standard,
                ));
                self.caption_button.set(window.button(
                    "Subtitles",
                    CAPTIONS,
                    Icon::Captions,
                    ButtonStyle::Standard,
                ));
                self.audio_button.set(window.button(
                    "Audio",
                    AUDIO,
                    Icon::Audio,
                    ButtonStyle::Standard,
                ));
                self.subtitle_text
                    .set(window.child("STATIC", "", 15, SS_CENTER, 0));
                self.subtitle_text.get().show(false);
                window.accept_drops();
                self.seek.set(window.child(
                    "msctls_trackbar32",
                    "Seek",
                    10,
                    WS_TABSTOP | TBS_NOTICKS,
                    0,
                ));
                self.volume.set(window.child(
                    "msctls_trackbar32",
                    "Volume",
                    11,
                    WS_TABSTOP | TBS_NOTICKS,
                    0,
                ));
                self.volume_label
                    .set(window.child("STATIC", "Volume", 0, 0, 0));
                self.status
                    .set(window.child("STATIC", "Open a local media file.", 12, 0, 0));
                self.seek
                    .get()
                    .send(TBM_SETRANGEMAX, 1, SEEK_STEPS as isize);
                self.volume.get().send(TBM_SETRANGEMAX, 1, 100);
                self.volume.get().send(TBM_SETPOS, 1, 100);
                self.play.get().enable(false);
                self.seek.get().enable(false);
                // SAFETY: Both window handles belong to this UI thread. The subclass receives
                // only the parent HWND as reference data and removes itself on destruction.
                unsafe {
                    let _ = SetWindowSubclass(
                        HWND(self.video.get().raw()),
                        Some(video_proc),
                        1,
                        window.raw() as usize,
                    );
                };
                if let Some(path) = std::env::args_os().nth(1) {
                    self.begin(window, path.into());
                }
            }
            WM_COMMAND if high(w) == 0 => self.command(window, low(w)),
            WM_WORK => self.finish(window),
            WM_DROPFILES => {
                // SAFETY: The shell transfers an owned drop handle in this message.
                if let Some(path) = unsafe { dropped_file(w) } {
                    self.begin(window, path);
                }
            }
            WM_SIZE => {
                self.layout(window);
                self.video.get().invalidate();
            }
            VIDEO_PAINT => {
                if self.ready.get() {
                    if let Some(player) = self.player() {
                        // SAFETY: The player owns the still-live video child as its display window.
                        unsafe {
                            let _ = player.UpdateVideo();
                        }
                    }
                }
            }
            WM_TIMER if w == POSITION_TIMER => self.update_position(),
            WM_HSCROLL if l == self.seek.get().raw() as isize => {
                let request = u32::from(low(w));
                if request == TB_THUMBTRACK {
                    self.dragging.set(true);
                } else if request == TB_ENDTRACK {
                    if self.dragging.replace(false) {
                        self.seek_to(window);
                    }
                } else if request == TB_THUMBPOSITION {
                    self.dragging.set(false);
                    self.seek_to(window);
                } else {
                    self.seek_to(window);
                }
            }
            WM_HSCROLL if l == self.volume.get().raw() as isize => {
                if self.ready.get() {
                    self.set_volume(window);
                }
            }
            WM_DESTROY => {
                self.reset(window);
                return None;
            }
            _ => return None,
        }
        Some(0)
    }

    fn key(&self, window: Window, key: u16) -> bool {
        if key == 0x7A || (key == VK_ESCAPE && self.full.active()) {
            self.command(window, FULL);
        } else if key == 0x4F && key_down(VK_CONTROL) {
            self.command(window, OPEN);
        } else if key == VK_SPACE && !self.open.get().has_focus() {
            self.toggle(window);
        } else {
            return false;
        }
        true
    }
}

pub fn run() {
    // SAFETY: The main thread owns the STA. All player and callback references release before
    // feather_native::run returns, and CoUninitialize balances only successful initialization.
    match unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.ok() {
        Ok(()) => {
            feather_native::run(Brand::Media, "Feather Media", 860, 620, Player::default());
            unsafe { CoUninitialize() };
        }
        Err(error) => Window::default().error(&format!("{COMPONENTS}\n\n{error}")),
    }
}
