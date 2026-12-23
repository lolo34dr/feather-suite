use std::{env, fs, path::PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=assets/icons");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo provides OUT_DIR"));
    println!("cargo:icon_dir={}", out.display());
    for file in fs::read_dir("assets/icons").expect("read Feather icons") {
        let path = file.expect("read icon entry").path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("svg") {
            continue;
        }
        let source = fs::read(&path).expect("read SVG");
        let tree = resvg::usvg::Tree::from_data(&source, &Default::default())
            .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
        let mut pixels = resvg::tiny_skia::Pixmap::new(32, 32).expect("allocate icon");
        let scale = resvg::tiny_skia::Transform::from_scale(
            32.0 / tree.size().width(),
            32.0 / tree.size().height(),
        );
        resvg::render(&tree, scale, &mut pixels.as_mut());
        let name = path.file_stem().expect("icon has a file name");
        // RT_ICON uses a 32-bit, bottom-up DIB and a monochrome AND mask.
        let mut dib = Vec::new();
        for field in [40u32, 32, 64, 0x0020_0001, 0, 0, 0, 0, 0, 0] {
            dib.extend(field.to_le_bytes());
        }
        for row in pixels.pixels().as_chunks::<32>().0.iter().rev() {
            for pixel in row {
                dib.extend([pixel.blue(), pixel.green(), pixel.red(), pixel.alpha()]);
            }
        }
        for row in pixels.pixels().as_chunks::<32>().0.iter().rev() {
            let mask = row.iter().fold(0u32, |bits, pixel| {
                (bits << 1) | u32::from(pixel.alpha() == 0)
            });
            dib.extend(mask.to_be_bytes());
        }
        fs::write(out.join(name).with_extension("dib"), &dib).expect("write native icon");
        if name.to_string_lossy().starts_with("app-") {
            let mut resource = Vec::new();
            entry(&mut resource, 0, 0, &[]);
            entry(&mut resource, 3, 1, &dib);
            // GRPICONDIR references RT_ICON #1, whose bytes are identical to the window icon.
            let mut group = vec![0, 0, 1, 0, 1, 0, 32, 32, 0, 0, 1, 0, 32, 0];
            group.extend((dib.len() as u32).to_le_bytes());
            group.extend(1u16.to_le_bytes());
            entry(&mut resource, 14, 1, &group);
            fs::write(out.join(name).with_extension("res"), resource)
                .expect("write executable icon");
        }
    }
}

fn entry(out: &mut Vec<u8>, kind: u16, id: u16, data: &[u8]) {
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(32u32.to_le_bytes());
    for ordinal in [u16::MAX, kind, u16::MAX, id] {
        out.extend(ordinal.to_le_bytes());
    }
    out.extend([0u8; 16]);
    out.extend(data);
    out.resize(out.len().next_multiple_of(4), 0);
}
