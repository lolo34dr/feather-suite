// The per-user registrations advertise formats available through Feather and baseline Windows codecs.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum FileApp {
    Text,
    Image,
    Files,
    Media,
}

impl FileApp {
    pub const ALL: [Self; 4] = [Self::Text, Self::Image, Self::Files, Self::Media];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Text => "Feather Text",
            Self::Image => "Feather Image",
            Self::Files => "Feather Files",
            Self::Media => "Feather Media",
        }
    }

    pub const fn token(self) -> &'static str {
        match self {
            Self::Text => "Text",
            Self::Image => "Image",
            Self::Files => "Files",
            Self::Media => "Media",
        }
    }

    pub const fn exe(self) -> &'static str {
        match self {
            Self::Text => "feather-text.exe",
            Self::Image => "feather-image.exe",
            Self::Files => "feather-files.exe",
            Self::Media => "feather-media.exe",
        }
    }

    pub const fn prog_id(self) -> &'static str {
        match self {
            Self::Text => "Feather.Text.Document",
            Self::Image => "Feather.Image.Picture",
            Self::Files => "Feather.Files.Folder",
            Self::Media => "Feather.Media.File",
        }
    }

    pub const fn document_type(self) -> &'static str {
        match self {
            Self::Text => "Plain text documents",
            Self::Image => "Pictures",
            Self::Files => "Filesystem folders",
            Self::Media => "Audio and video files",
        }
    }
}

pub fn association_types(app: FileApp) -> &'static [&'static str] {
    match app {
        FileApp::Text => &[".txt", ".log", ".md", ".ini", ".csv", ".json"],
        FileApp::Image => &[
            ".jpg", ".jpeg", ".png", ".gif", ".bmp", ".tif", ".tiff", ".ico", ".webp",
        ],
        FileApp::Files => &[],
        FileApp::Media => &[
            ".mp4", ".mkv", ".avi", ".mov", ".ts", ".m2ts", ".3gp", ".mp3", ".m4a", ".aac", ".wav",
            ".wmv", ".wma", ".flac",
        ],
    }
}
