#![cfg(windows)]

use std::path::Path;
use windows::core::{GUID, PCWSTR};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};

struct MediaFoundation;

impl MediaFoundation {
    fn start() -> windows::core::Result<Self> {
        // SAFETY: This test thread initializes COM and balances both successful startup calls.
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
            if let Err(error) = MFStartup(MF_VERSION, MFSTARTUP_FULL) {
                CoUninitialize();
                return Err(error);
            }
        }
        Ok(Self)
    }
}

impl Drop for MediaFoundation {
    fn drop(&mut self) {
        // SAFETY: All reader and sample references have dropped on the initializing thread.
        unsafe {
            let _ = MFShutdown();
            CoUninitialize();
        }
    }
}

fn decode(
    path: &Path,
    stream: MF_SOURCE_READER_CONSTANTS,
    major: &GUID,
    subtype: &GUID,
) -> windows::core::Result<bool> {
    let path = feather_native::wide(path);
    let stream = stream.0 as u32;
    // SAFETY: Media Foundation is initialized on the test thread. The path is NUL-terminated
    // and the outputs of the synchronous calls refer to live local variables.
    unsafe {
        let reader = MFCreateSourceReaderFromURL(PCWSTR(path.as_ptr()), None)?;
        reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
        reader.SetStreamSelection(stream, true)?;
        let media_type = MFCreateMediaType()?;
        media_type.SetGUID(&MF_MT_MAJOR_TYPE, major)?;
        media_type.SetGUID(&MF_MT_SUBTYPE, subtype)?;
        reader.SetCurrentMediaType(stream, None, &media_type)?;
        for _ in 0..120 {
            let mut sample = None;
            let mut flags = 0;
            reader.ReadSample(stream, 0, None, Some(&mut flags), None, Some(&mut sample))?;
            if let Some(sample) = sample {
                if sample.GetTotalLength()? > 0 {
                    return Ok(true);
                }
            }
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                break;
            }
        }
        Ok(false)
    }
}

#[test]
fn windows_decodes_mp3_and_h264_aac() -> windows::core::Result<()> {
    let _platform = MediaFoundation::start()?;
    let fixtures = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures");
    let mp4 = fixtures.join("clip.mp4");
    assert!(
        decode(
            &fixtures.join("tone.mp3"),
            MF_SOURCE_READER_FIRST_AUDIO_STREAM,
            &MFMediaType_Audio,
            &MFAudioFormat_PCM
        )?,
        "MP3 should produce PCM samples"
    );
    assert!(
        decode(
            &mp4,
            MF_SOURCE_READER_FIRST_AUDIO_STREAM,
            &MFMediaType_Audio,
            &MFAudioFormat_PCM
        )?,
        "AAC should produce PCM samples"
    );
    assert!(
        decode(
            &mp4,
            MF_SOURCE_READER_FIRST_VIDEO_STREAM,
            &MFMediaType_Video,
            &MFVideoFormat_NV12
        )?,
        "H.264 should produce NV12 frames"
    );
    Ok(())
}
