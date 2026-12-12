//! Reading the files UnrealEd imports textures from, as its texture
//! factory reads them.

use usagi_io::{BmpReader, Image, PcxReader, Reader, Unusable, texture_factory};
use usagi_pkg::{Color, TextureFormat};

/// A PCX header: `planes` planes of 8 bits, from (`x0`, `y0`) to (`x1`,
/// `y1`), `bytes_per_line` bytes in each plane's line.
fn pcx_header(
    planes: u8,
    bits: u8,
    (x0, y0, x1, y1): (u16, u16, u16, u16),
    bytes_per_line: u16,
) -> Vec<u8> {
    let mut h = vec![0; 128];
    h[0] = 10;
    h[1] = 5;
    h[2] = 1;
    h[3] = bits;
    for (at, v) in [(4, x0), (6, y0), (8, x1), (10, y1)] {
        h[at..at + 2].copy_from_slice(&v.to_le_bytes());
    }
    h[65] = planes;
    h[66..68].copy_from_slice(&bytes_per_line.to_le_bytes());
    h
}

/// A palette of 256 colours, colour `i` being (`i`, `i + 1`, `i + 2`).
fn pcx_palette() -> Vec<u8> {
    (0..=255u8)
        .flat_map(|i| [i, i.wrapping_add(1), i.wrapping_add(2)])
        .collect()
}

fn color(r: u8, g: u8, b: u8, a: u8) -> Color {
    Color { r, g, b, a }
}

#[test]
fn an_8_bit_pcx_is_p8_with_its_palette() {
    // 2×2, from (1, 1): a run of 3 of colour 7, then colour 9 on its own;
    // the stream is read as one, whatever the lines' length says.
    let mut file = pcx_header(1, 8, (1, 1, 2, 2), 4);
    file.extend([0xC3, 7, 9]);
    file.extend([12]);
    file.extend(pcx_palette());
    let image = PcxReader.read(&file).unwrap();
    assert_eq!(image.format, TextureFormat::P8);
    assert_eq!((image.levels[0].width, image.levels[0].height), (2, 2));
    assert_eq!(image.levels[0].data, [7, 7, 7, 9]);
    assert_eq!(image.palette.len(), 256);
    assert_eq!(image.palette[7], color(7, 8, 9, 255));
    // A run past the end is cut short; a run of 0 adds nothing.
    let mut file = pcx_header(1, 8, (0, 0, 1, 0), 2);
    file.extend([0xC0, 1, 0xC5, 3]);
    file.extend(pcx_palette());
    assert_eq!(PcxReader.read(&file).unwrap().levels[0].data, [3, 3]);
    assert_eq!(PcxReader.extension(), "pcx");
}

#[test]
fn a_24_bit_pcx_is_rgba8_with_no_alpha_read_a_line_at_a_time() {
    // 2×2, each line red, then green, then blue: a run of 3 covers the red
    // and the first green, and goes no further than the line.
    let mut file = pcx_header(3, 8, (0, 0, 1, 1), 2);
    file.extend([0xC3, 50, 60, 70, 80]);
    file.extend([1, 2, 3, 4, 5, 6]);
    let image = PcxReader.read(&file).unwrap();
    assert_eq!(image.format, TextureFormat::Rgba8);
    // Stored blue first; alpha 0.
    assert_eq!(
        image.levels[0].data,
        [70, 50, 50, 0, 80, 60, 50, 0, 5, 3, 1, 0, 6, 4, 2, 0]
    );
    // A run longer than the line goes on into the next plane; an empty run
    // reads the next byte; a line longer than the image isn't skipped past.
    let mut file = pcx_header(3, 8, (0, 0, 1, 0), 4);
    file.extend([0xC0, 1, 0xC4, 9, 0xC2, 8]);
    let image = PcxReader.read(&file).unwrap();
    assert_eq!(image.levels[0].data, [8, 9, 9, 0, 8, 9, 9, 0]);
}

#[test]
fn unusable_pcx_files() {
    let error = |file: &[u8]| PcxReader.read(file).unwrap_err();
    assert_eq!(
        error(&[0; 10]),
        Unusable::Unsupported("it isn't a PCX file".to_string())
    );
    assert_eq!(
        error(&pcx_header(1, 8, (0, 0, 2, 0), 3)),
        Unusable::Malformed("it's 3×1: texture dimensions are not powers of two".to_string())
    );
    assert!(matches!(
        error(&pcx_header(1, 8, (1, 0, 0, 0), 1)),
        Unusable::Malformed(_)
    ));
    assert_eq!(
        error(&pcx_header(4, 8, (0, 0, 0, 0), 1)),
        Unusable::Unsupported("PCX uses an unsupported format (4/8)".to_string())
    );
    // Cut short in a run, after one, or in its palette.
    let mut file = pcx_header(1, 8, (0, 0, 1, 0), 2);
    file.push(0xC2);
    assert_eq!(
        error(&file),
        Unusable::Malformed("it ends before its last pixel".to_string())
    );
    let mut file = pcx_header(1, 8, (0, 0, 1, 0), 2);
    file.push(5);
    assert_eq!(error(&file), error(&pcx_header(1, 8, (0, 0, 0, 0), 1)));
    let mut file = pcx_header(1, 8, (0, 0, 0, 0), 1);
    file.extend([5; 100]);
    assert_eq!(
        error(&file),
        Unusable::Malformed("it has no palette".to_string())
    );
    let mut file = pcx_header(3, 8, (0, 0, 0, 0), 1);
    file.push(0xC1);
    assert!(matches!(error(&file), Unusable::Malformed(_)));
    assert!(matches!(
        error(&pcx_header(3, 8, (0, 0, 0, 0), 1)),
        Unusable::Malformed(_)
    ));
}

/// A BMP file's headers: `width`×`height`, `bits` bits, `used` colours,
/// with the pixels `offset` bytes from the start.
fn bmp_header(
    width: i32,
    height: i32,
    bits: u16,
    compression: u32,
    used: u32,
    offset: u32,
) -> Vec<u8> {
    let mut h = b"BM".to_vec();
    h.extend(0u32.to_le_bytes());
    h.extend(0u32.to_le_bytes());
    h.extend(offset.to_le_bytes());
    h.extend(40u32.to_le_bytes());
    h.extend(width.to_le_bytes());
    h.extend(height.to_le_bytes());
    h.extend(1u16.to_le_bytes());
    h.extend(bits.to_le_bytes());
    h.extend(compression.to_le_bytes());
    h.extend([0; 12]);
    h.extend(used.to_le_bytes());
    h.extend(0u32.to_le_bytes());
    h
}

#[test]
fn an_8_bit_bmp_is_p8_from_the_bottom_row() {
    // 2×2 with 2 colours; rows are padded to 4 bytes.
    let mut file = bmp_header(2, 2, 8, 0, 2, 54 + 8);
    file.extend([10, 20, 30, 0, 40, 50, 60, 0]);
    file.extend([0, 1, 0, 0, 1, 1, 0, 0]);
    let image = BmpReader.read(&file).unwrap();
    assert_eq!(image.format, TextureFormat::P8);
    assert_eq!(image.levels[0].data, [1, 1, 0, 1]);
    assert_eq!(image.palette[0], color(30, 20, 10, 255));
    assert_eq!(image.palette[1], color(60, 50, 40, 255));
    // The rest are opaque black.
    assert_eq!(image.palette[255], color(0, 0, 0, 255));
    assert_eq!(image.palette.len(), 256);
    // A colour with alpha keeps every colour's alpha; with no count of
    // colours used, there are 256.
    let mut file = bmp_header(1, 1, 8, 0, 0, 54 + 1024);
    let mut palette = vec![0; 1024];
    palette[3] = 7;
    file.extend(palette);
    file.extend([0, 0, 0, 0]);
    let image = BmpReader.read(&file).unwrap();
    assert_eq!(image.palette[0], color(0, 0, 0, 7));
    assert_eq!(image.palette[1], color(0, 0, 0, 0));
    assert_eq!(BmpReader.extension(), "bmp");
}

#[test]
fn bmps_of_24_and_16_bits() {
    // 24 bits: opaque RGBA8, rows padded to 4 bytes.
    let mut file = bmp_header(1, 2, 24, 0, 0, 54);
    file.extend([1, 2, 3, 0, 4, 5, 6, 0]);
    let image = BmpReader.read(&file).unwrap();
    assert_eq!(image.format, TextureFormat::Rgba8);
    assert_eq!(image.levels[0].data, [4, 5, 6, 255, 1, 2, 3, 255]);
    // 16 bits: G16, rows not padded.
    let mut file = bmp_header(1, 2, 16, 0, 0, 54);
    file.extend([1, 2, 3, 4]);
    let image = BmpReader.read(&file).unwrap();
    assert_eq!(image.format, TextureFormat::G16);
    assert_eq!(image.levels[0].data, [3, 4, 1, 2]);
}

#[test]
fn unusable_bmp_files() {
    let error = |file: &[u8]| BmpReader.read(file).unwrap_err();
    assert_eq!(
        error(b"BM"),
        Unusable::Unsupported("it isn't a BMP file".to_string())
    );
    assert!(matches!(
        error(&bmp_header(3, 1, 24, 0, 0, 54)),
        Unusable::Malformed(_)
    ));
    // Rows from the top.
    assert!(matches!(
        error(&bmp_header(1, -1, 24, 0, 0, 54)),
        Unusable::Malformed(_)
    ));
    assert_eq!(
        error(&bmp_header(1, 1, 8, 1, 0, 54)),
        Unusable::Unsupported("RLE compression of BMP images not supported".to_string())
    );
    assert_eq!(
        error(&bmp_header(1, 1, 32, 0, 0, 54)),
        Unusable::Unsupported("BMP uses an unsupported format (1/32)".to_string())
    );
    assert_eq!(
        error(&bmp_header(1, 1, 8, 0, 1, 54)),
        Unusable::Malformed("it ends in its palette".to_string())
    );
    for bits in [8, 24, 16] {
        let mut file = bmp_header(1, 1, bits, 0, 1, 58);
        file.extend([0; 4]);
        assert_eq!(
            error(&file),
            Unusable::Malformed("it ends before its last pixel".to_string()),
            "{bits}"
        );
    }
}

fn tga(kind: u8, width: u16, height: u16, bits: u8, descriptor: u8, data: &[u8]) -> Vec<u8> {
    let mut file = vec![0, 0, kind, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    file.extend(width.to_le_bytes());
    file.extend(height.to_le_bytes());
    file.extend([bits, descriptor]);
    file.extend(data);
    file
}

fn level(image: &Image) -> (TextureFormat, usize, usize, Vec<u8>) {
    let l = &image.levels[0];
    (image.format, l.width, l.height, l.data.clone())
}

#[test]
fn the_factory_reads_by_extension_and_contents() {
    // BMP and PCX by their readers, in any case of extension.
    let mut bmp = bmp_header(1, 1, 24, 0, 0, 54);
    bmp.extend([1, 2, 3, 0]);
    assert_eq!(
        texture_factory("BMP", &bmp).unwrap(),
        BmpReader.read(&bmp).unwrap()
    );
    let mut pcx = pcx_header(1, 8, (0, 0, 0, 0), 1);
    pcx.push(4);
    pcx.extend(pcx_palette());
    assert_eq!(
        texture_factory("pcx", &pcx).unwrap(),
        PcxReader.read(&pcx).unwrap()
    );
    // Anything else, or a file that isn't what its extension says.
    let bad = Unusable::Unsupported("Bad image format for texture import".to_string());
    for (extension, file) in [
        ("dds", &bmp[..]),
        ("bmp", &pcx[..]),
        ("pcx", &bmp[..]),
        ("tga", &bmp[..10]),
        ("bmp", b"BM"),
        ("pcx", &pcx[..100]),
    ] {
        assert_eq!(
            texture_factory(extension, file).unwrap_err(),
            bad,
            "{extension}"
        );
    }
}

#[test]
fn the_factory_reads_tga_rows_from_the_bottom_whatever_the_descriptor_says() {
    // 32 bits, 1×2, its descriptor saying from the top: read from the bottom.
    let image = texture_factory("tga", &tga(2, 1, 2, 32, 0x28, &[1, 2, 3, 4, 5, 6, 7, 8])).unwrap();
    assert_eq!(
        level(&image),
        (TextureFormat::Rgba8, 1, 2, vec![5, 6, 7, 8, 1, 2, 3, 4])
    );
    // 24 bits: opaque.
    let image = texture_factory("TGA", &tga(2, 2, 1, 24, 0, &[1, 2, 3, 4, 5, 6])).unwrap();
    assert_eq!(
        level(&image),
        (TextureFormat::Rgba8, 2, 1, vec![1, 2, 3, 255, 4, 5, 6, 255])
    );
    // 16 bits: G16.
    let image = texture_factory("tga", &tga(2, 1, 1, 16, 0, &[1, 2])).unwrap();
    assert_eq!(level(&image), (TextureFormat::G16, 1, 1, vec![1, 2]));
    // The ID and colour map are skipped: 4 entries of 24 bits.
    let mut file = tga(2, 1, 1, 24, 0, &[]);
    file[0] = 2;
    file[5..7].copy_from_slice(&4u16.to_le_bytes());
    file[7] = 24;
    file.extend([0; 2 + 12]);
    file.extend([7, 8, 9]);
    let image = texture_factory("tga", &file).unwrap();
    assert_eq!(level(&image).3, [7, 8, 9, 255]);
    // Run-length encoded: a run of 3, then 1 raw, crossing rows.
    let image = texture_factory(
        "tga",
        &tga(10, 2, 2, 24, 0, &[0x82, 1, 2, 3, 0x00, 4, 5, 6]),
    )
    .unwrap();
    assert_eq!(
        level(&image).3,
        [1, 2, 3, 255, 4, 5, 6, 255, 1, 2, 3, 255, 1, 2, 3, 255]
    );
    // The last run may go past the end.
    let image = texture_factory("tga", &tga(10, 1, 1, 16, 0, &[0x83, 9, 9])).unwrap();
    assert_eq!(level(&image).3, [9, 9]);
}

#[test]
fn tga_the_factory_refuses() {
    let error = |file: Vec<u8>| texture_factory("tga", &file).unwrap_err();
    assert_eq!(
        error(tga(2, 1, 1, 8, 0, &[0])),
        Unusable::Unsupported("TGA uses an unsupported bit-depth: 8".to_string())
    );
    assert_eq!(
        error(tga(10, 1, 1, 8, 0, &[0])),
        Unusable::Unsupported("TGA uses an unsupported rle-compressed bit-depth: 8".to_string())
    );
    assert_eq!(
        error(tga(3, 1, 1, 8, 0, &[0])),
        Unusable::Unsupported("TGA is an unsupported type: 3".to_string())
    );
    let short = Unusable::Malformed("it ends before its last pixel".to_string());
    assert_eq!(error(tga(2, 1, 1, 24, 0, &[1, 2])), short);
    assert_eq!(error(tga(10, 1, 1, 24, 0, &[])), short);
    assert_eq!(error(tga(10, 1, 1, 24, 0, &[0x00, 1])), short);
    // An ID past the end of the file.
    let mut file = tga(2, 1, 1, 24, 0, &[]);
    file[0] = 50;
    assert_eq!(error(file), short);
}
