//! What an object looks or sounds like: a texture's image, and a sound's
//! format and length, played with the system's own player.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use usagi_io::{Audio, AudioFormat, Image, Pixels};
use usagi_runtime::usagi_pkg::{
    Package, Palette, Scope, Sound, TEXTURE_MIPS_VERSION, TextureFormat,
};
use usagi_runtime::{Value, Values};

use crate::data::{Data, class_path};

/// What can be previewed of an object.
pub enum Preview {
    Texture(TexturePreview),
    Sound(SoundPreview),
}

pub struct TexturePreview {
    /// Format, size and mipmaps.
    pub about: String,
    pub picture: Picture,
}

pub struct SoundPreview {
    pub about: Vec<String>,
    pub audio: Audio,
}

/// An object's preview, if its class has one; why it can't be shown, if
/// it can't. Only the classes themselves have one: a subclass's native
/// data doesn't start with its class's alone (a sound group's isn't a
/// sound's).
pub fn preview(data: &Data, object: &Scope, values: &Values) -> Option<Result<Preview, String>> {
    let class = class_path(&object.package, object.export);
    if class.eq_ignore_ascii_case("Engine.Texture") {
        Some(texture(data, object, values).map(Preview::Texture))
    } else if class.eq_ignore_ascii_case("Engine.Sound") {
        Some(sound(object).map(Preview::Sound))
    } else {
        None
    }
}

/// Where an export's native data starts, after its properties.
fn native_start(package: &Package, export: usize) -> Result<usize, String> {
    package.native_start(export).map_err(|e| e.to_string())
}

fn texture(data: &Data, object: &Scope, values: &Values) -> Result<TexturePreview, String> {
    let package = &object.package;
    if package.summary.version() < TEXTURE_MIPS_VERSION {
        return Err(format!(
            "textures before version {} aren't read",
            TEXTURE_MIPS_VERSION
        ));
    }
    // From the object's values, which hold its class's defaults where it
    // has no tags: `TEXF_P8`, no palette, not masked.
    let format = match values.find("Format", 0) {
        Some(Value::Byte(b)) => TextureFormat::from_byte(*b),
        _ => TextureFormat::P8,
    };
    let masked = matches!(values.find("bMasked", 0), Some(Value::Bool(true)));
    let palette = match values.find("Palette", 0) {
        Some(Value::Object(Some(path))) if format == TextureFormat::P8 => {
            let scope = data
                .find(&path.path)
                .ok_or_else(|| format!("its palette, {}, can't be found", path))?;
            let start = native_start(&scope.package, scope.export)?;
            let (palette, _) = scope
                .package
                .read_native::<Palette>(scope.export, start)
                .map_err(|e| format!("its palette, {}: {}", path, e))?;
            Some(palette)
        }
        _ => None,
    };
    let start = native_start(package, object.export)?;
    let (texture, _) = package
        .texture(object.export, start)
        .map_err(|e| e.to_string())?;
    let image = Image::from_texture(&texture, format, palette.as_ref(), masked)
        .map_err(|e| e.to_string())?;
    let level = &image.levels[0];
    let about = format!(
        "{:?} {}×{}, {} mipmap{}",
        format,
        level.width,
        level.height,
        image.levels.len(),
        if image.levels.len() == 1 { "" } else { "s" }
    );
    Ok(TexturePreview {
        about,
        picture: picture(&image),
    })
}

/// An image's pixels, as red, green, blue and alpha, in rows from the top.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<[u8; 4]>,
}

/// An image's largest mipmap, for drawing.
fn picture(image: &Image) -> Picture {
    let level = &image.levels[0];
    let rgba = match image.pixels() {
        Pixels::Rgba(rgba) => rgba
            .chunks_exact(4)
            .map(|p| [p[0], p[1], p[2], p[3]])
            .collect(),
        Pixels::Gray(gray) => gray.iter().map(|&g| [g, g, g, 255]).collect(),
        Pixels::Gray16(gray) => gray
            .iter()
            .map(|&g| {
                let g = (g >> 8) as u8;
                [g, g, g, 255]
            })
            .collect(),
    };
    Picture {
        width: level.width,
        height: level.height,
        rgba,
    }
}

/// What transparent pixels are drawn over.
const BACKGROUND: [u8; 3] = [24, 24, 24];

/// A picture drawn with half-block characters (`▀`, its top half in the
/// foreground colour and its bottom half in the background), two pixels to
/// a character, as big as fits in `columns` × `rows` keeping its shape.
/// Each pixel drawn is the average of the picture's pixels it covers, over
/// a dark background where they're transparent.
pub fn halfblocks(picture: &Picture, columns: u16, rows: u16) -> Vec<Line<'static>> {
    let (w, h) = (picture.width, picture.height);
    if w == 0 || h == 0 || columns == 0 || rows == 0 {
        return Vec::new();
    }
    let (max_w, max_h) = (usize::from(columns), usize::from(rows) * 2);
    // The largest size, up or down, that fits; at least a pixel each way.
    let (out_w, out_h) = if max_w * h <= max_h * w {
        (max_w, (max_w * h / w).max(1))
    } else {
        ((max_h * w / h).max(1), max_h)
    };
    let pixel = |ox: usize, oy: usize| -> Color {
        let (x0, y0) = (ox * w / out_w, oy * h / out_h);
        let x1 = ((ox + 1) * w / out_w).max(x0 + 1);
        let y1 = ((oy + 1) * h / out_h).max(y0 + 1);
        let mut sum = [0u64; 3];
        let mut count = 0u64;
        for y in y0..y1 {
            for x in x0..x1 {
                let [r, g, b, a] = picture.rgba[y * w + x];
                let a = u64::from(a);
                for (s, (c, bg)) in sum.iter_mut().zip([r, g, b].into_iter().zip(BACKGROUND)) {
                    *s += (u64::from(c) * a + u64::from(bg) * (255 - a)) / 255;
                }
                count += 1;
            }
        }
        let [r, g, b] = sum.map(|s| (s / count) as u8);
        Color::Rgb(r, g, b)
    };
    (0..out_h.div_ceil(2))
        .map(|row| {
            let spans: Vec<Span> = (0..out_w)
                .map(|x| {
                    let top = pixel(x, row * 2);
                    let style = if row * 2 + 1 < out_h {
                        Style::new().fg(top).bg(pixel(x, row * 2 + 1))
                    } else {
                        Style::new().fg(top)
                    };
                    Span::styled("▀", style)
                })
                .collect();
            Line::from(spans)
        })
        .collect()
}

fn sound(object: &Scope) -> Result<SoundPreview, String> {
    let package = &object.package;
    let start = native_start(package, object.export)?;
    let (sound, _) = package
        .read_native::<Sound>(object.export, start)
        .map_err(|e| e.to_string())?;
    let audio = Audio::from_sound(&sound);
    let about = match audio.format {
        AudioFormat::Wav => wav_info(&audio.data).unwrap_or_else(|| vec!["WAV".to_string()]),
        AudioFormat::Unknown => vec![format!(
            "{} ({} bytes), not a WAV file",
            package.name(sound.file_type.0 as usize),
            audio.data.len()
        )],
    };
    Ok(SoundPreview { about, audio })
}

/// What a WAV file's `fmt ` and `data` chunks say: its encoding, channels,
/// rate and length. `None` if they can't be found.
pub fn wav_info(wav: &[u8]) -> Option<Vec<String>> {
    let mut pos = 12;
    let mut format = None;
    let mut data_size = None;
    while pos + 8 <= wav.len() {
        let id = &wav[pos..pos + 4];
        let size = u32::from_le_bytes(wav[pos + 4..pos + 8].try_into().ok()?) as usize;
        let body = wav.get(pos + 8..(pos + 8 + size).min(wav.len()))?;
        match id {
            b"fmt " if body.len() >= 16 => {
                let u16_at = |i: usize| u16::from_le_bytes([body[i], body[i + 1]]);
                let u32_at = |i: usize| u32::from_le_bytes(body[i..i + 4].try_into().unwrap());
                format = Some((u16_at(0), u16_at(2), u32_at(4), u32_at(8), u16_at(14)));
            }
            b"data" => data_size = Some(size),
            _ => {}
        }
        // Chunks are padded to an even size.
        pos += 8 + size + (size & 1);
    }
    let (encoding, channels, rate, bytes_per_second, bits) = format?;
    let encoding = match encoding {
        1 => format!("PCM {}-bit", bits),
        2 => "ADPCM".to_string(),
        other => format!("encoding {}", other),
    };
    let channels = match channels {
        1 => "mono".to_string(),
        2 => "stereo".to_string(),
        n => format!("{} channels", n),
    };
    let mut lines = vec![format!("WAV, {}, {}, {} Hz", encoding, channels, rate)];
    if let Some(size) = data_size.filter(|_| bytes_per_second > 0) {
        lines.push(format!(
            "{:.2} s",
            size as f64 / f64::from(bytes_per_second)
        ));
    }
    Some(lines)
}

/// A sound being played by an external player.
pub struct Player {
    child: Option<Child>,
    file: PathBuf,
}

impl Default for Player {
    fn default() -> Self {
        Player {
            child: None,
            file: std::env::temp_dir().join(format!("usagi-tui-{}.wav", std::process::id())),
        }
    }
}

impl Player {
    /// Whether a sound is playing.
    pub fn playing(&mut self) -> bool {
        match &mut self.child {
            Some(child) => matches!(child.try_wait(), Ok(None)),
            None => false,
        }
    }

    /// Plays a WAV file, stopping whatever was playing; which player it's
    /// playing with.
    pub fn play(&mut self, wav: &[u8]) -> Result<String, String> {
        self.stop();
        std::fs::write(&self.file, wav).map_err(|e| format!("{}: {}", self.file.display(), e))?;
        for (name, args) in players(&self.file) {
            let spawned = Command::new(name)
                .args(&args)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
            if let Ok(child) = spawned {
                self.child = Some(child);
                return Ok(name.to_string());
            }
        }
        Err("no audio player was found (pw-play, paplay, aplay or ffplay)".to_string())
    }

    pub fn stop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.stop();
        let _ = std::fs::remove_file(&self.file);
    }
}

/// The players to try, in order, and their arguments to play `file`.
fn players(file: &Path) -> Vec<(&'static str, Vec<String>)> {
    let file = file.display().to_string();
    if cfg!(windows) {
        let script = format!(
            "(New-Object Media.SoundPlayer '{}').PlaySync()",
            file.replace('\'', "''")
        );
        vec![(
            "powershell",
            vec!["-NoProfile".into(), "-Command".into(), script],
        )]
    } else if cfg!(target_os = "macos") {
        vec![("afplay", vec![file])]
    } else {
        vec![
            ("pw-play", vec![file.clone()]),
            ("paplay", vec![file.clone()]),
            ("aplay", vec!["-q".into(), file.clone()]),
            (
                "ffplay",
                vec![
                    "-nodisp".into(),
                    "-autoexit".into(),
                    "-loglevel".into(),
                    "quiet".into(),
                    file,
                ],
            ),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A WAV file's bytes: its `fmt ` chunk, then `data` of `size` bytes.
    fn wav(encoding: u16, channels: u16, rate: u32, bits: u16, size: u32) -> Vec<u8> {
        let block = channels * bits / 8;
        let mut fmt = Vec::new();
        fmt.extend(encoding.to_le_bytes());
        fmt.extend(channels.to_le_bytes());
        fmt.extend(rate.to_le_bytes());
        fmt.extend((rate * u32::from(block)).to_le_bytes());
        fmt.extend(block.to_le_bytes());
        fmt.extend(bits.to_le_bytes());
        let mut out = b"RIFF\0\0\0\0WAVE".to_vec();
        // An odd-sized chunk first, which is padded.
        out.extend(b"LIST\x03\0\0\0abc\0");
        out.extend(b"fmt ");
        out.extend((fmt.len() as u32).to_le_bytes());
        out.extend(fmt);
        out.extend(b"data");
        out.extend(size.to_le_bytes());
        out.extend(vec![0; size as usize]);
        out
    }

    #[test]
    fn wav_files() {
        assert_eq!(
            wav_info(&wav(1, 1, 22050, 16, 44100)).unwrap(),
            ["WAV, PCM 16-bit, mono, 22050 Hz", "1.00 s"]
        );
        assert_eq!(
            wav_info(&wav(2, 2, 44100, 4, 0)).unwrap()[0],
            "WAV, ADPCM, stereo, 44100 Hz"
        );
        assert_eq!(
            wav_info(&wav(3, 6, 8000, 8, 0)).unwrap()[0],
            "WAV, encoding 3, 6 channels, 8000 Hz"
        );
        // No `fmt ` chunk.
        assert_eq!(wav_info(b"RIFF\0\0\0\0WAVEdata\0\0\0\0"), None);
    }

    #[test]
    fn pictures_from_each_kind_of_pixels() {
        use usagi_io::Level;
        let level = |data: Vec<u8>| Level {
            width: 2,
            height: 1,
            data,
        };
        let image = |format, data| Image {
            format,
            levels: vec![level(data)],
            palette: Vec::new(),
        };
        // RGBA8 is stored blue first.
        let rgba = picture(&image(TextureFormat::Rgba8, vec![1, 2, 3, 4, 5, 6, 7, 8]));
        assert_eq!(rgba.rgba, [[3, 2, 1, 4], [7, 6, 5, 8]]);
        let gray = picture(&image(TextureFormat::L8, vec![9, 10]));
        assert_eq!(gray.rgba, [[9, 9, 9, 255], [10, 10, 10, 255]]);
        let gray16 = picture(&image(TextureFormat::G16, vec![0, 0x12, 0, 0xFF]));
        assert_eq!(
            gray16.rgba,
            [[0x12, 0x12, 0x12, 255], [0xFF, 0xFF, 0xFF, 255]]
        );
    }

    fn cell(line: &Line, x: usize) -> (Option<Color>, Option<Color>) {
        (line.spans[x].style.fg, line.spans[x].style.bg)
    }

    #[test]
    fn drawing_with_halfblocks() {
        // 4×4: the top half red, the bottom half transparent.
        let red = [255, 0, 0, 255];
        let clear = [0, 0, 0, 0];
        let picture = Picture {
            width: 4,
            height: 4,
            rgba: [vec![red; 8], vec![clear; 8]].concat(),
        };
        // 2×1 characters: 2×2 pixels, each the average of 2×2.
        let lines = halfblocks(&picture, 2, 1);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].spans.len(), 2);
        assert_eq!(
            cell(&lines[0], 0),
            (Some(Color::Rgb(255, 0, 0)), Some(Color::Rgb(24, 24, 24)))
        );
        // Room for more than its size: it's scaled up to fit, keeping its
        // shape (a wide area, so the height decides).
        let lines = halfblocks(&picture, 40, 4);
        assert_eq!((lines.len(), lines[0].spans.len()), (4, 8));
        // An odd number of pixel rows: the last character's bottom half is
        // left empty.
        let tall = Picture {
            width: 1,
            height: 3,
            rgba: vec![red; 3],
        };
        // 1×3 pixels in one column: three pixel rows, so two lines.
        assert_eq!(halfblocks(&tall, 1, 10).len(), 2);
        assert_eq!(halfblocks(&tall, 3, 3).len(), 3);
        let last = halfblocks(&tall, 1, 2);
        assert_eq!(cell(&last[1], 0).1, None);
        // Nothing to draw, or nowhere to draw it.
        assert!(halfblocks(&tall, 0, 5).is_empty());
        let empty = Picture {
            width: 0,
            height: 0,
            rgba: Vec::new(),
        };
        assert!(halfblocks(&empty, 5, 5).is_empty());
    }
}
