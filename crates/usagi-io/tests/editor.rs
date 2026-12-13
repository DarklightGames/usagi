//! What `TEXTURE IMPORT` makes of an image: mipmaps, colours, compression.

use usagi_io::{EditorOptions, Image, Level, Unusable, editor_texture};
use usagi_pkg::{Color, TextureFormat};

fn color(r: u8, g: u8, b: u8, a: u8) -> Color {
    Color { r, g, b, a }
}

fn image(
    format: TextureFormat,
    width: usize,
    height: usize,
    data: Vec<u8>,
    palette: Vec<Color>,
) -> Image {
    Image {
        format,
        levels: vec![Level {
            width,
            height,
            data,
        }],
        palette,
    }
}

/// A palette: 0 black, 1 white, 2 red, 3 dark grey (64), 4 mid grey (128),
/// 5 a green with a blue (0, 200, 90), then copies of black.
fn palette() -> Vec<Color> {
    let mut colors = vec![
        color(0, 0, 0, 255),
        color(255, 255, 255, 255),
        color(255, 0, 0, 255),
        color(64, 64, 64, 255),
        color(128, 128, 128, 255),
        color(0, 200, 90, 255),
    ];
    colors.resize(256, color(0, 0, 0, 255));
    colors
}

fn p8(width: usize, height: usize, data: Vec<u8>) -> Image {
    image(TextureFormat::P8, width, height, data, palette())
}

fn sizes(image: &Image) -> Vec<(usize, usize)> {
    image.levels.iter().map(|l| (l.width, l.height)).collect()
}

#[test]
fn a_p8_texture_without_mipmaps() {
    let options = EditorOptions {
        masked: true,
        alpha: true,
        ..Default::default()
    };
    let made = editor_texture(p8(2, 2, vec![1, 1, 2, 0]), &options).unwrap();
    assert_eq!(sizes(&made.image), [(2, 2)]);
    assert_eq!(made.palette, palette());
    // The average of the pixels' colours: (255 * 3) / 4 = 191.25 of red,
    // (255 * 2) / 4 of green and blue; alpha all 255.
    assert_eq!(made.mip_zero, Some(color(191, 127, 127, 255)));
    // The largest of each channel the pixels use.
    assert_eq!(made.max_color, color(255, 255, 255, 255));
    assert!(made.masked && made.alpha);
    let made = editor_texture(p8(1, 1, vec![3]), &EditorOptions::default()).unwrap();
    assert_eq!(made.max_color, color(64, 64, 64, 255));
}

#[test]
fn p8_mipmaps_are_averaged_in_true_colour_and_matched_to_the_palette() {
    let options = EditorOptions {
        mips: true,
        ..Default::default()
    };
    // White and black average to 127, nearest mid grey (128); then the
    // grey, red, black and white average again, from true colours.
    let made = editor_texture(p8(4, 2, vec![1, 0, 2, 2, 0, 1, 2, 2]), &options).unwrap();
    assert_eq!(sizes(&made.image), [(4, 2), (2, 1), (1, 1)]);
    assert_eq!(made.image.levels[1].data, [4, 2]);
    // (127 + 255) / 2 = 191 red, 63 green and blue: red is nearer (8 ×
    // 63² + 4 × 64² + 63²) than the mid grey (8 × 65² + 4 × 63² + 65²).
    assert_eq!(made.image.levels[2].data, [2]);
    // `MaxColor` is of every mipmap's colours.
    assert_eq!(made.max_color, color(255, 255, 255, 255));
    // Of colours as near, the first wins; green is weighed 8, red 4.
    let made = editor_texture(p8(2, 1, vec![5, 5]), &options).unwrap();
    assert_eq!(made.image.levels[1].data, [5]);
}

#[test]
fn masked_p8_mipmaps_average_only_what_isnt_colour_0() {
    let options = EditorOptions {
        mips: true,
        masked: true,
        ..Default::default()
    };
    // Top left: three white and one masked: white. Top right: one red, three
    // masked: masked.
    let made = editor_texture(
        p8(
            4,
            4,
            vec![
                1, 1, 2, 0, //
                1, 0, 0, 0, //
                3, 3, 4, 4, //
                3, 3, 4, 4,
            ],
        ),
        &options,
    )
    .unwrap();
    assert!(made.masked);
    assert_eq!(made.image.levels[1].data, [1, 0, 3, 4]);
    // From the true colours: white, dark grey and mid grey: (255 + 64 +
    // 128) / 3 = 149, nearest mid grey; colour 0 isn't matched.
    assert_eq!(made.image.levels[2].data, [4]);
    // A column: a pixel is its own neighbour across, so one pixel counts
    // twice.
    let made = editor_texture(p8(1, 2, vec![1, 0]), &options).unwrap();
    assert_eq!(made.image.levels[1].data, [1]);
    let made = editor_texture(p8(2, 1, vec![0, 2]), &options).unwrap();
    assert_eq!(made.image.levels[1].data, [2]);
}

fn rgba(width: usize, height: usize, pixel: impl Fn(usize) -> [u8; 4]) -> Image {
    image(
        TextureFormat::Rgba8,
        width,
        height,
        (0..width * height).flat_map(pixel).collect(),
        Vec::new(),
    )
}

#[test]
fn rgba8_textures_lose_masked_and_have_a_quarter_of_the_average() {
    let source = rgba(2, 2, |i| [i as u8 * 40, 0, 0, 255]);
    let options = EditorOptions {
        masked: true,
        ..Default::default()
    };
    let made = editor_texture(source.clone(), &options).unwrap();
    assert!(!made.masked);
    assert_eq!(made.mip_zero, source.mip_zero().ok());
    assert_eq!(made.max_color, color(255, 255, 255, 255));
    assert!(made.palette.is_empty());
    assert_eq!(made.image, source);
    let options = EditorOptions {
        mips: true,
        ..Default::default()
    };
    let made = editor_texture(source.clone(), &options).unwrap();
    assert_eq!(made.image, source.with_mipmaps().unwrap());
}

#[test]
fn modulated_and_additive_mipmaps_have_a_border() {
    // 8×8 white: the 4×4 mipmap's edge is the border, its middle white.
    let source = rgba(8, 8, |_| [255; 4]);
    let options = EditorOptions {
        modulated: true,
        ..Default::default()
    };
    let made = editor_texture(source.clone(), &options).unwrap();
    assert_eq!(made.mip_zero, Some(color(128, 128, 128, 0)));
    assert_eq!(sizes(&made.image), [(8, 8), (4, 4), (2, 2), (1, 1)]);
    let grey = [128, 128, 128, 0];
    let level = &made.image.levels[1].data;
    assert_eq!(level[..4], grey);
    assert_eq!(level[5 * 4..5 * 4 + 4], [255; 4]);
    assert_eq!(made.image.levels[3].data, grey);
    let options = EditorOptions {
        additive: true,
        ..Default::default()
    };
    let made = editor_texture(source, &options).unwrap();
    assert_eq!(made.mip_zero, Some(color(0, 0, 0, 0)));
    assert_eq!(made.image.levels[2].data, [0; 16]);
}

#[test]
fn compressed_textures() {
    let options = EditorOptions {
        dxt: Some(TextureFormat::Dxt5),
        ..Default::default()
    };
    // Without mipmaps, and with: they're made by the compression.
    let source = rgba(4, 4, |i| [i as u8 * 16, 0, 0, 255]);
    let made = editor_texture(source.clone(), &options).unwrap();
    assert_eq!(
        made.image,
        source.compress(TextureFormat::Dxt5, false).unwrap()
    );
    assert_eq!(made.mip_zero, source.mip_zero().ok());
    let mipped = EditorOptions {
        mips: true,
        ..options.clone()
    };
    let made = editor_texture(source.clone(), &mipped).unwrap();
    assert_eq!(sizes(&made.image).len(), 3);
    // A masked P8 one's colour 0 is transparent; its palette is kept.
    let masked = EditorOptions {
        masked: true,
        ..options.clone()
    };
    let made = editor_texture(p8(4, 4, vec![0; 16]), &masked).unwrap();
    assert_eq!(made.palette, palette());
    let mut transparent = palette();
    transparent[0] = color(0, 0, 0, 0);
    let expected = image(TextureFormat::P8, 4, 4, vec![0; 16], transparent)
        .compress(TextureFormat::Dxt5, false)
        .unwrap();
    assert_eq!(made.image, expected);
    // G16 isn't compressed, and has no MipZero; it keeps `bMasked`.
    let g16 = image(TextureFormat::G16, 1, 1, vec![1, 2], Vec::new());
    let made = editor_texture(g16.clone(), &masked).unwrap();
    assert_eq!(made.image, g16);
    assert_eq!(made.mip_zero, None);
    assert!(made.masked);
}

#[test]
fn what_texture_import_refuses() {
    let error = |image: Image, options: EditorOptions| editor_texture(image, &options).unwrap_err();
    assert_eq!(
        error(rgba(3, 2, |_| [0; 4]), EditorOptions::default()),
        Unusable::Malformed(
            "it can't be imported because its dimensions are not powers of two (3×2)".to_string()
        )
    );
    let modulated = EditorOptions {
        modulated: true,
        ..Default::default()
    };
    assert!(matches!(
        error(p8(1, 1, vec![0]), modulated.clone()),
        Unusable::Unsupported(m) if m.contains("not P8")
    ));
    let compressed = EditorOptions {
        dxt: Some(TextureFormat::Dxt1),
        ..modulated
    };
    assert!(matches!(
        error(rgba(1, 1, |_| [0; 4]), compressed),
        Unusable::Unsupported(m) if m.contains("nvDXT")
    ));
    let not_dxt = EditorOptions {
        dxt: Some(TextureFormat::Rgba8),
        ..Default::default()
    };
    assert!(matches!(
        error(rgba(1, 1, |_| [0; 4]), not_dxt),
        Unusable::Unsupported(m) if m.contains("only DXT1")
    ));
    assert_eq!(
        error(
            image(TextureFormat::L8, 1, 1, vec![0], Vec::new()),
            EditorOptions::default()
        ),
        Unusable::Unsupported("a texture isn't imported from TEXF_L8".to_string())
    );
}
