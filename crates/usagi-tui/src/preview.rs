//! What an object looks or sounds like: a texture's image, and a sound's
//! format and length, played with the system's own player.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use image::DynamicImage;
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
    pub image: DynamicImage,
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
        image: dynamic_image(&image),
    })
}

/// An image's largest mipmap, for drawing.
fn dynamic_image(image: &Image) -> DynamicImage {
    let level = &image.levels[0];
    let (w, h) = (level.width as u32, level.height as u32);
    let image = match image.pixels() {
        Pixels::Rgba(rgba) => image::RgbaImage::from_raw(w, h, rgba).map(DynamicImage::ImageRgba8),
        Pixels::Gray(gray) => image::GrayImage::from_raw(w, h, gray).map(DynamicImage::ImageLuma8),
        Pixels::Gray16(gray) => {
            image::ImageBuffer::from_raw(w, h, gray).map(DynamicImage::ImageLuma16)
        }
    };
    image.expect("as many pixels as its size")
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
    fn images_from_each_kind_of_pixels() {
        use usagi_io::Level;
        let level = |data: Vec<u8>| Level {
            width: 2,
            height: 1,
            data,
        };
        let rgba = Image {
            format: TextureFormat::Rgba8,
            levels: vec![level(vec![0; 8])],
            palette: Vec::new(),
        };
        assert_eq!(dynamic_image(&rgba).width(), 2);
        let gray = Image {
            format: TextureFormat::L8,
            levels: vec![level(vec![0; 2])],
            palette: Vec::new(),
        };
        assert!(matches!(dynamic_image(&gray), DynamicImage::ImageLuma8(_)));
        let gray16 = Image {
            format: TextureFormat::G16,
            levels: vec![level(vec![0; 4])],
            palette: Vec::new(),
        };
        assert!(matches!(
            dynamic_image(&gray16),
            DynamicImage::ImageLuma16(_)
        ));
    }
}
