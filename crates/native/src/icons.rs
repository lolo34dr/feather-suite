use crate::*;
use std::cell::RefCell;
use std::collections::BTreeMap;

const DIB_WORDS: usize = (40 + 32 * 32 * 4 + 128) / 4;

macro_rules! glyphs {
    ($($kind:ident => $file:literal),+ $(,)?) => {
        #[derive(Clone, Copy)]
        #[repr(u8)]
        pub enum Icon { $($kind),+ }
        impl Icon {
            pub(crate) const ALL: &'static [Self] = &[$(Self::$kind),+];
            fn bytes(self) -> &'static [u8; DIB_WORDS * 4] {
                match self { $(Self::$kind => include_bytes!(concat!(env!("OUT_DIR"), "/", $file, ".dib"))),+ }
            }
        }
    }
}

glyphs!(
    New => "new", Open => "open", Save => "save", Search => "search", Wrap => "wrap",
    Left => "left", Right => "right", Up => "up", Minus => "minus", Plus => "plus",
    Fit => "fit", Rotate => "rotate", Full => "full", Info => "info", Play => "play",
    Pause => "pause", Audio => "audio", Captions => "captions", Install => "install",
    Check => "check", Settings => "settings", Home => "home", Desktop => "desktop",
    Text => "text", Image => "image", Files => "files",
    AppText => "app-text", AppImage => "app-image", AppFiles => "app-files",
    AppMedia => "app-media", AppSetup => "app-setup",
);

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(usize)]
pub enum ButtonStyle {
    Standard,
    Primary,
    IconOnly,
}

impl Icon {
    pub(crate) fn handle(self, ink: Option<u32>) -> HICON {
        thread_local! {
            // Each process has one UI thread. The cached icon handles live for that process.
            static CACHE: RefCell<BTreeMap<(u8, Option<u32>), HICON>> = const { RefCell::new(BTreeMap::new()) };
        }
        CACHE.with_borrow_mut(|cache| {
            *cache.entry((self as u8, ink)).or_insert_with(|| {
                // Icon resources require DWORD alignment. Tint premultiplied pixel data using
                // the chosen foreground, retaining the source SVG's antialiased alpha channel.
                let mut dib = [0u32; DIB_WORDS];
                for (word, bytes) in dib.iter_mut().zip(self.bytes().as_chunks::<4>().0) {
                    *word = u32::from_le_bytes(*bytes);
                }
                if let Some(ink) = ink {
                    let [red, green, blue, _] = ink.to_le_bytes();
                    for word in &mut dib[10..10 + 32 * 32] {
                        let alpha = word.to_le_bytes()[3];
                        let blend =
                            |channel: u8| (u16::from(channel) * u16::from(alpha) / 255) as u8;
                        *word = u32::from_le_bytes([blend(blue), blend(green), blend(red), alpha]);
                    }
                }
                // SAFETY: dib is DWORD-aligned, contains an RT_ICON, and remains live through creation.
                unsafe {
                    CreateIconFromResourceEx(
                        dib.as_ptr().cast(),
                        (DIB_WORDS * 4) as u32,
                        1,
                        0x30000,
                        32,
                        32,
                        LR_DEFAULTCOLOR,
                    )
                }
            })
        })
    }
}
