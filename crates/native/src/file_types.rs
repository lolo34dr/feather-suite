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
    pub const DEFAULT_CANDIDATES: [Self; 3] = [Self::Text, Self::Image, Self::Media];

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

/// The mappings used by a Windows administrator's default associations policy.
pub fn default_associations_xml() -> String {
    use std::fmt::Write as _;
    let mut xml =
        String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\r\n<DefaultAssociations>\r\n");
    for app in FileApp::DEFAULT_CANDIDATES {
        for extension in association_types(app) {
            write!(
                xml,
                "  <Association Identifier=\"{}\" ProgId=\"{}\" ApplicationName=\"{}\" />\r\n",
                extension,
                app.prog_id(),
                app.name()
            )
            .expect("writing to a String is infallible");
        }
    }
    xml.push_str("</DefaultAssociations>\r\n");
    xml
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn policy_contains_each_supported_extension_once_for_its_app() {
        let xml = default_associations_xml();
        assert!(xml.contains("<DefaultAssociations>"));
        assert!(xml.ends_with("</DefaultAssociations>\r\n"));
        let mut seen = BTreeSet::new();
        for app in FileApp::DEFAULT_CANDIDATES {
            for extension in association_types(app) {
                assert!(seen.insert(extension));
                assert!(xml.contains(&format!(
                    "<Association Identifier=\"{extension}\" ProgId=\"{}\" ApplicationName=\"{}\" />",
                    app.prog_id(), app.name()
                )));
            }
        }
        assert_eq!(xml.matches("<Association ").count(), seen.len());
        assert!(!xml.contains(FileApp::Files.prog_id()));
    }
}
